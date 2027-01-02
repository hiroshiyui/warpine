# Unverified behaviour

Choices Warpine made where no public source settles what OS/2 does. Each is a
guess to check if a reference turns up. Open work is in [TODOs](TODOs.md). Newer
features keep this list in their ADR, under "Warpine's choices (unverified)".

## Presentation Manager

- **Queues, windows and DDE**:
  a post or timer for `HWND_DESKTOP` / `HWND_OBJECT` (or a window made before any queue) goes to the queue of the lowest-numbered thread that has one; a program has at most 65,536 windows (`PMERR_INSUFFICIENT_MEMORY`);
  a `WinCreateMenu` template whose size field is below 10 reads 4096 bytes.
- **Scroll bars**: the keys a focused bar takes (the arrows along its axis, Page Up / Page Down on both kinds, no Home / End), `SB_ENDSCROLL` on the key's release; the tracking outline's look without `SBS_AUTOTRACK`.
- **Pointers**: which controls send `WM_CONTROLPOINTER` (every built-in control class but frames, menus and title bars), the I-beam only for entry fields and MLEs; the sizing border's hit width (the renderer's 6 pels) for the sizing arrows.
- **Keyboard menus** (ADR-0117):
  F10 highlighting without dropping, Alt's release as the toggle, the keys and the items they skip, F1's `WM_HELP` mp1 = 0 and that F1 is a system accelerator; `WM_INITMENU` / `WM_MENUEND` with `FID_MENU` for the bar and the bar item's id for a pull-down, the menu bar's handle in mp2 for pull-downs (which are no windows in Warpine), and `WM_MENUSELECT(FALSE)` on every highlight change.
- **Slider button 2**: the arm jumping to the pointer at once, and the slider holding the pointer until button 2 is released.
- **Notebook looks**:
  the back-page corners and the binding opposite, the rounded / polygon tab cuts (5 pels), the spiral loops, and a notebook button's `hImage` as a square left of its text; `BKS_TABTEXT*` and `BKS_STATUSTEXT*` not counting with `BKS_TABBEDDIALOG`.
- **Circular slider** (ADR-0120, `pm_circslider.rs`):
  its look and sizes, the defaults (0–100, value 0, step 1, a tick every 10), the 270° sweep from lower left (`CSS_360`:
  from the top), what `CSS_MIDPOINT` and `CSS_PROPORTIONALTICKS` do, how fast the value scrolls to the pointer, `CSN_CHANGED` / `CSN_TRACKING` carrying the value as a SHORT (also for `CSM_SETVALUE`), `CSN_SETFOCUS` with TRUE / FALSE, and the refusals of an empty range, a step of 0 and a value outside the range;
  `CSN_QUERYBACKGROUNDCOLOR` asked on every paint, an answer of 0 keeping the default background.
- **Menu cascades** (`pm_menubar.rs`):
  where a cascade opens (beside its row, overlapping the pull-down by 2 pels, to the left without room on the right, moved up to stay inside the frame), Right / Enter / a mnemonic opening it and Left / Esc closing it, Right inside it moving along the bar, and `WM_INITMENU` with the row's item id before it opens.
- **Menu `WM_MEASUREITEM`**: sent when an owner-drawn item's pull-down first drops (the reference: when the menu control is created); a reply of 0 taking `rclItem.yTop`; rows at most 256 pels.
- **Menu items** (`pm_menuitems.rs`):
  `MM_QUERYITEM`'s `hwndSubMenu` a pull-down handle made on demand, never drawn, answering for its item at any depth of its menu and empty once the item is gone (ADR-0155), the check mark at the right of a pull-down row;
  the `FID_SYSMENU` window made on demand with the renderer's system commands under one `SC_SYSMENU` item (the reference does not describe the system menu's items), and a disabled Close also refusing the close button.
- **Message boxes**:
  a box without `MB_MOVEABLE` keeping its title bar (and the close button); `MB_SYSTEMMODAL` across programs only through the desktop server, and not for a package's process; a non-modal `WinMessageBox2` returning its handle;
  `WM_MSGBOXINIT` / `WM_MSGBOXDISMISS` posted, not sent; at most 16 buttons; `PMERR_PARAMETER_OUT_OF_RANGE` for a bad button count; a program without a PM desktop getting the default button's id.
- **Text controls**:
  - `DRAG_SCROLL_MS` 100 ms, also the default `SV_FIRSTSCROLLRATE` / `SV_SCROLLRATE`, and that timer serving text controls, spin buttons and sliders as well as scroll bars;
  - `SV_CURSORRATE` as the time between toggles;
  - the IME area spanning the caret's line;
  - `WinSetSysValue` keeping only the rates and `SETTABLE_SYS_VALUES` (`pm_sysvalue.rs`), with Warpine's own ranges; their defaults (`SV_DBLCLKTIME` 500 ms; `SV_ALARM` and `SV_INSERTMODE` on; `SV_ANIMATION` off; both menu delays 0);
    the double-click area centred on the first press, and a press after a double click counted as a single one again (`src/gui/clicks.rs`); scripted presses keeping their own count;
    a cascade waiting for `SV_MENUROLLUPDELAY` changing nothing on the screen meanwhile, and its roll-down after that counted from the pointer's arrival;
  - Enter passed on after `LN_ENTER`;
  - `MLM_SETWRAP` returning TRUE;
  - Space toggling the cursor item in `LS_EXTENDEDSEL`;
  - `MLN_*` mp2 (the handle for focus notifications, 0 for `MLN_CHANGE`);
  - `LM_DELETEITEM` out of range returning the count;
  - only the CUA clipboard keys (no Ctrl+C/X/V).
- **Containers** (more in ADR-0065, 0067):
  - (ADR-0249, round 7d) the order of squares for `CMA_PERIMETER` and of those past the grid; squares counted from the top; an icon snapped to the nearest free square, a tie to the lower number;
  - the sign of the sort function's answer: a negative one puts p1 first, as in C; the Reference's table, which says the opposite, is taken as a misprint;
  - `CN_QUERYDELTA` once for each time the threshold is passed, and again at the very end; the anchor of the view when records come above it;
  - a view of rows moves by whole rows; the z-order counts in the icon view only; the workspace of the views of rows;
  - what a hidden text leaves on the picture (selection, cursor); `CRA_SOURCE` as a dotted frame; column headings never drawn by the owner, the title's `pRecord` NULL;
  - a record's own `flRecordAttr` and `ptlIcon` following the last change of any container;
    a shared record inserted without the cursor, selection and filtering another container gave it;
    records that bring a second cursor (or selection, where one is) losing it to the one the container has;
  - a notification dropped when the record it names was removed while the owner handled an earlier one;
  - a picture in a heading as high as a line of text; a row of the details view with `CFA_TOP` / `CFA_BOTTOM` keeping 2 pels from its edge;
  - `CM_SETRECORDEMPHASIS` sending `CN_EMPHASIS`;
  - `CM_QUERYRECORDEMPHASIS` matching all bits;
  - `RECORDCORE.cb` as the core size;
  - an edit kept, not discarded, when the focus leaves its MLE without a click;
  - `CM_PAINTBACKGROUND` asked once for the whole window (a split details view too, `idWindow` the container's id), and only of a subclassed container;
  - inserted records freed on destruction;
  - default `CNRINFO` values: icon view, no line spacing, indentation 16;
  - `lScrollInc` in pels;
  - a NULL record expanding or collapsing all;
  - `pStorage` NULL for `pSortRecord`;
  - a stable sort;
  - `ptlIcon` as the lower-left corner;
  - 8-pel arrangement spacing, 16-pel tree icons;
  - mini handles falling back to the normal ones;
  - the filter asked about children, and `CMA_FILTER` passing over filtered records;
  - `cbText` counting the NUL;
  - `CN_REALLOCPSZ` for unchanged text;
  - the split bar's place and sizes;
  - the 16-pel horizontal step;
  - `CM_SCROLLWINDOW(CMA_HORIZONTAL)` scrolling the left pane;
  - `OWNERITEM` fields of `WM_DRAWITEM`;
  - the guest cell holding an edited title;
  - mouse / key selection rules read from the PM Guide.
- **Notebooks**:
  - notifications on inserting the first page or deleting the top one;
  - the cursor over tabs and buttons, and where it begins; `BKN_NEWPAGESIZE` after any change of the page area;
  - `BKN_PAGESELECTEDPENDING` for `BKM_TURNTOPAGE`;
  - the owner of a loaded page dialog;
  - where the buttons' `WM_COMMAND` goes;
  - `BKA_MAXBUTTONID` as a limit;
  - a tab bitmap replacing the text;
  - arrows scrolling without turning.
- **Embedded dialogs** (ADR-0069):
  - the title bar's inactive colours, and clicks on it reaching the dialog;
  - Tab crossing between the dialog and the client's controls, and the client's `WinDefWindowProc` taking Tab.
- **Drag and drop**:
  - button 2 with a 4-pel threshold;
  - equal strings sharing a handle;
  - `xDrop` / `yDrop` updated at each `DM_DRAGOVER`;
  - a container passing its owner's `CN_DRAGOVER` reply on;
  - the drag image (ADR-0045):
    drawn as the pointer, at most 256 × 256 pels, a red "no" sign over the hot spot when refused, polygons and icon outlines (`DRG_POLYGON`, `DRG_TRANSPARENT`) drawn black one pel wide, an outline pel being an opaque one with a transparent or missing neighbour, at most 512 polygon points, `DrgSetDragImage` outside a drag only checking the `DRAGINFO`;
  - container target emphasis as an outline or an insertion line, and the ordered drop bands (a row's upper half before it, the lower half after; mixed: the middle half on the row); `CN_DROP` naming the record under the pointer;
  - value sets: `VSDRAGINIT.cx` / `cy` as the offset to the item's origin, `VSDRAGINFO` with row and column 0 off a `VIA_DROPONABLE` item;
  - more in ADR-0068: file items, host drops, the operation keys, `WM_ENDDRAG`, the owner getting the gestures.
- **Buttons**:
  - `BM_CLICK(FALSE)` highlighting only;
  - `BM_CLICK` on a disabled button doing nothing;
  - the highlighted check-box look;
  - `BM_SETDEFAULT` changing `BS_DEFAULT`;
  - `BM_SETCHECK` with mp1 > 2;
  - auto three-state order 0 → 1 → 2 → 0;
  - `BN_CLICKED` on arrow-key selection;
  - an unchecked radio group having no tab stop.
- **Dialogs and `WM_DESTROY`**:
  - owned windows destroyed before the frame's children;
  - the focus of a destroyed window going to no window; that of a closed dialog going back to the window that had it;
  - IBM `rc` frame control data;
  - the `msgFirst > msgLast` bounds in `WinGetMsg`.
- **Message boxes**:
  - Esc without a Cancel button doing nothing;
  - staying open after Help;
  - layout and icons (Warpine's own), centred on the desktop.
- **Frames**:
  - the key → `SC_*` mapping (from the OS/2 1.2 Quick Reference card);
  - `WM_SYSCOMMAND` mp2 of chrome actions;
  - the `SWP` of `WM_MINMAXFRAME` (client changes ignored);
  - restoring a frame that was maximized and then minimized;
  - the minimized look (a 96 × 73 icon at the bottom left: the frame's icon or `SPTR_PROGRAM` at 32 pels, the title below on up to two lines, wrapped at a word and the rest shortened, on the title colours while active);
  - activation moving on minimize / hide;
  - `SWP_ACTIVATE` / `SWP_DEACTIVATE` for frames only;
  - no `WM_SIZE` for an unchanged size;
  - the hide button replacing the minimize button;
  - `SC_HIDE` without a hide button.
- **Static controls' pictures**: `SS_ICON` / `SS_BITMAP` from the module of the nearest dialog holding the control that was loaded from one (`WinLoadDlg`'s `hmod`), else the executable; PM's lookup is not described.
- **System and pop-up menus**:
  - item order, mnemonics and accelerator texts (GG24-3732);
  - which items are enabled when;
  - no `WM_INITMENU` / `WM_MENUSELECT` / `WM_MENUEND` for the system menu; a pop-up's owner getting them as owner calls (`WM_INITMENU` before the menu shows and as each cascade opens, a cascade's changes showing from the next opening; button 1 when no `PU_MOUSEBUTTONn` is given; `WM_MENUSELECT` and `WM_MENUEND` when its thread next dispatches a message, woken by a `WM_NULL` to the menu);
  - the first arrow of a keyboard size picking the edge, through `WM_TRACKFRAME` too (no edge flags, `Tracker::pick_edges`), and the pointer's first motion picking it by its direction (ADR-0089);
  - the pointer taking a keyboard move or size over, moving the frame by as much as it moves, the keys working on after it, and a click ending it;
  - Alt+F11 as Hide's key (the system menu's text), hiding by the accelerator only a frame with a hide button;
  - a frame's carets and text cursor hidden while it is moved or sized;
  - the 8-pel step;
  - `WM_SIZE` once at the end;
  - `WinPopupMenu`'s `(x, y)` as the bottom-left corner, and `PU_POSITIONONITEM` centring;
  - a pop-up menu's cascades:
    one on the right of its row (or on the left without room), opened as soon as the pointer rests on the row, Esc and Left closing one level, and a conditional cascade's default applying to any row of the pop-up whose cascade holds it (ADR-0052);
  - menus kept on the desktop.
- **Input**:
  - Shift+F10 replacing its `WM_CHAR`;
  - three lines per wheel notch, mp1 the id of the window's scroll bar (0: none), a scroll bar's owner taking the wheel;
  - whether PM queues chrome clicks too;
  - static controls letting the pointer through;
  - the search continuing after `HT_TRANSPARENT`;
  - `HT_ERROR` without the alarm;
  - only `WinQueryQueueStatus` resetting its "added since" word.
- **Pointers**:
  - NULLHANDLE as the desktop;
  - the arrow initially and after the current pointer is destroyed;
  - "invert screen" pels drawn black;
  - bitmap-array choice ignoring the display size;
  - pen / object pointers shown as the arrow.
- **PM errors**:
  - every code with `SEVERITY_ERROR`;
  - the conditions of the codes the reference lists without one (EDM2's copies of its pages):
    `PMERR_INVALID_FLAG` from `WinInvalidateRect` for a `fIncludeChildren` other than 0 or 1; `PMERR_INV_HPS` from `WinBeginPaint` for an HPS that is none; `PMERR_NO_MSG_QUEUE` from `WinCreateWindow` on a thread without a queue;
    `PMERR_INVALID_HWND` from `WinSetDlgItemText` / `WinQueryDlgItemText` for an item the dialog does not have (the query writes an empty string); `WinStartTimer` lists no codes, so it records none;
  - success leaving the error alone;
  - `WinGetMsg` returning FALSE for a bad filter, and `WinQueryWindow` returning 0 for a bad code;
  - `WinSendDlgItemMsg` / `WinSetWindowUShort` codes (inferred);
  - frame window words not bounded;
  - an `HWND_OBJECT` ancestor hiding a window;
  - `PMERR_INVALID_HWND` for a descendant as parent;
  - `WinSetWindowPtr(QWP_PFNWP)` acting as a subclass;
  - `WinSetParent` keeping the relative position;
  - frames moved under windows not drawn;
  - the window text through a window's procedure (ADR-0209):
    `WinQueryWindowText`'s result the string's length in the program's buffer;
    the window-parameter messages not sent to another program's window, nor to a built-in one not subclassed (another thread's window gets them as a send across threads since round thirteen P2, its procedure run on the calling thread as every in-process send);
    a spin button's or combination box's own field changes sent through the field's subclass only from an API call of the program (not from a modal dialog's loop, nor a timer's spin),
    one change per message handled (an earlier one set directly), the owner's `SPBN_CHANGE` / `CBN_EFCHANGE` told after the subclass answered and only when it took the change (a refusal leaves a spin button's value changed and its field not);
    the window-parameter sends run no send hooks; control data refused when set;
    a WE program's `WNDPARAMS` and `CREATESTRUCT` at the offsets clang gives `<os2/pm.h>`'s packed structures for x86-64, a `pszText` past 4 GB in a `WNDPARAMS` a built-in window answers not reached (FALSE).
- **Menu cascades**: three levels below a pull-down at most; a cascade opening as soon as the pointer rests on its row (no delay); moving to another row closing the levels below it.
- **Bars growing with their fonts** (Warpine's own):
  a title or menu bar keeps the system font's room around a taller face's text, at most 96 pels (`MAX_BAR_HEIGHT`); its buttons grow in height only; `SV_CYTITLEBAR` / `SV_CYMENU` stay the system font's;
  a pull-down's rows are 16 pels and as much more as its face's line is taller than the system font's, unless the owner measured them; embedded dialogs, message boxes, the standard dialogs and VIO windows keep the system font's bars.
- **Title-bar look** (ADR-0140):
  the Warp 4-style pictograms' sizes, the system menu's mini-icon and the close button's X are Warpine's own drawing of the public look; frame icons:
  `WM_SETICON` refusing a handle that is no pointer, a system pointer kept but drawn as the default mini-icon, a missing `FCF_ICON` resource leaving no icon, the icon scaled by nearest pel into the system menu and beside a minimized frame's title; the controls' two-pel bevels and their colours; anti-aliasing the controls' and title bar's pictograms (OS/2 draws them pel-exact).
- **Window lookups and colours**:
  - `WinWindowFromPoint` skipping hidden, not disabled, windows;
  - the `PMERR_*` codes for bad counts / pointers / keys;
  - `WinEnumDlgItem` eligibility;
  - `WinQueryClassInfo` for built-in classes;
  - case-sensitive class names;
  - `HWND_DESKTOP` from `WinQueryDesktopWindow`;
  - a double click counting as a press;
  - `WinGetKeyState` per queue (a copy of the state at each queue's last input read; the latest state for a queue that has read none), and the lock keys' toggle bits taken from the host at the first key event;
  - `PMERR_NO_MSG_QUEUE` from `WinQueryMsgPos` / `WinQueryMsgTime`;
  - `WM_SYSCOLORCHANGE` posted;
  - `LCOL_PURECOLOR` ignored.
- **Scroll bars and text cursor**:
  - an 8-pel minimum slider;
  - a new bar at 0..0;
  - `cTotal` 0 meaning no thumb size;
  - a click not taking the focus;
  - one cursor per queue;
  - `CURSOR_SETPOS` from a non-owner returning FALSE;
  - negative sizes extending left / down;
  - `rclClip` defaulting to the window;
  - `WinQueryCursorInfo` reading the caller's queue;
  - no `WM_TIMER(TID_CURSOR)` to the application.
- **Rectangles and `WinDrawText`**:
  - `WinPtInRect` excluding the right / top edges;
  - (0, 0, 0, 0) as the empty result;
  - NULL pointers failing silently;
  - coordinates not limited to 16 bits;
  - the `DT_WORDBREAK` count including trailing blanks;
  - nothing drawn with `DT_QUERYEXTENT`, and the inclusive extent;
  - `DT_ERASERECT` in the background colour;
  - `DT_HALFTONE` as the mean colour;
  - `~` as the mnemonic prefix;
  - no clipping;
  - `DT_EXTERNALLEADING` adding nothing.
- **Painting**:
  - `WinBeginPaint` with nothing to update drawing unclipped;
  - (0, 0, 0, 0) from `WinQueryUpdateRect` for a valid window;
  - `WinScrollWindow` clipping to the scroll rectangle, and failing for `HWND_DESKTOP`;
  - `WinDefWindowProc(WM_PAINT)` validating only;
  - a border without `DB_AREAATTRS` in solid `clrFore`;
  - `DB_DLGBORDER` details;
  - negative border widths as 0.
- **Controls**:
  - a dropped combination-box list reaching outside its parent;
  - spin-button wrap at the limits;
  - case-insensitive array matching;
  - every slider and value-set size and colour.
- **Standard dialogs**: the mp2 parameters, the `FDM_ERROR` ids, the `FNTI_*` bits, the `STYLECHANGE` layout. The file dialog's own messages (2026-12-03):
  Warpine's texts ("The drive is not valid.", "The path or file name is not valid.", "<file> already exists.
  Do you want to replace it?"), shown as non-modal, moveable message boxes over the dialog (`MB_ERROR` / `MB_WARNING`, No the default), the dialog staying open after an error whatever the box's answer; `FDM_ERROR` answers other than 0 not acted on; the replace question asked for the first file only and not for Apply; no question when the dialog procedure has validated the file.
- **Codepages**: whether CP1004 lacks Windows-1252's ƒ (0x83).
- **GPI**:
  - `LINETYPE_*` dashes and `PATSYM_*` bits (Warpine's own);
  - collinear `GpiPointArc` points drawn as a straight path;
  - thick cosmetic lines as `round(width)` pels;
  - each pel of a filled and outlined area painted once;
  - an inclusive target in `GpiWCBitBlt` / `GpiDrawBits`;
  - image fonts ignoring angle and shear under `CM_MODE1`;
  - whether `WinDrawText` / `WinFillRect` follow the transforms.
- **Desktop server**: the handling of a stalled client (later fix packs are said to time out).
  Stacking changes of API calls sent in the `Report` after the call, and a frame announced there placed before it is drawn (ADR-0108, item 7).
  Activation reports (ADR-0108):
  which activations are claims (`WinSetActiveWindow`, a switch, a click, `SWP_ACTIVATE`, the VIO window again), a click on the active frame counted as one, a round trip to the server after an API call that changed the active frame.
- **Icons by `.TYPE`** (ADR-0164):
  the Breeze icon of each of the 18 predefined types (BASIC, COBOL, assembler and resource files as `text-x-generic`, metafiles as `image-x-generic`); a data file's first predefined type winning over its extension; the Text Editor's `accessories-text-editor`.
- **HiDPI step 2b's design** (ADR-0159, not yet built):
  pel `i` covering host pixels `round(i·dp)` to `round((i+1)·dp)`; a one-pel line as `round(dp)` pixels at its cells' start; memory presentation spaces kept at dp 1; pels read back at their cells' centres.
- **The desktop server ending on a signal** (ADR-0052):
  SIGTERM, SIGINT and SIGHUP as the signals that end it; the 7-s grace period (`SIGNAL_GRACE`) and a second signal ending it at once; exit status 128 + the signal when it is ended that way.
- **Disabled buttons** (`pm_controls.rs`, `pm_window.rs`): the label in the grey of disabled menu items (`0x808080`), the box or face as when enabled; `WinEnableWindow` repaints built-in controls whose state changes.
- **PM limits**: a logical colour table holds at most 4096 entries in all (`GpiCreateLogColorTable` past that:
  `PMERR_INSUFFICIENT_MEMORY`, nothing changed); a process holds at most 4096 accelerator tables (`WinCreateAccelTable`:
  `PMERR_HEAP_OUT_OF_MEMORY`; `WinLoadAccelTable` / `FCF_ACCELTABLE`:
  NULLHANDLE) and 16384 pointers it made (`PMERR_HEAP_OUT_OF_MEMORY`); their handles wrap past `u32::MAX`, skipping those in use; `WinCreateCursor` cuts coordinates and the clip to ±2²⁷; `WinQuerySwitchList` with a 1–3-byte buffer fails with `PMERR_INVALID_PARM`; `GpiRestorePS` restores the saved clip into a new region when the old one is selected into another PS.
- **GUI limits**:
  a pop-up menu level, a pull-down and a title or menu bar are cut at the desktop's size (at most `MAX_SURFACE_DIM`), the items past it not shown;
  each thread's upright and transformed glyph caches hold at most 8 MB each and keep no raster over 64 KB, and are cleared, not trimmed, when full;
  at most 32 sounds play at once and 128 audio commands wait, a sound past them is not played (as without audio).
- **Stem snapping** (ADR-0158): text up to 32 px is snapped and advances by the hinter's whole-pixel advances, italic text is not snapped.
- **Menu selection frame** (ADR-0149):
  drawn in `SYSCLR_BUTTONDARK` / `SYSCLR_BUTTONLIGHT`, and kept when a program changes `SYSCLR_MENUHILITEBGND`; the padding (7 pels each side of a menu-bar item, pull-down text 9 pels in, 2 pels below a menu's last row).
- **Help bitmaps** (ADR-0146, Warpine's own):
  at most 4096 pels a side and 64 pictures a page; 4 pels above and below; a picture that does not decode leaves an empty row; the LZW decoder widening its codes one entry before the encoder (from wipfc's encoder and checked on its output, not on IBM's compiler's).
- **The font dialog's filters and sample** (`pm_fontdlg.rs`, 2026-12-07, Warpine's own):
  the style entries' font type (`FNTI_VECTORFONT`, never `FNTI_SYNTHESIZED`); a refused chosen style giving way to the first left; `FNTM_UPDATEPREVIEW` sent once per change, after the `FNTM_*CHANGED` notifications; statics drawing `PP_FONTNAMESIZE`'s `.Underscore` 2 pels above the line's bottom and `.Strikeout` at its middle, single-line text only.
- **Title-bar and menu presentation parameters** (`pm_presparam.rs`, 2026-12-07, Warpine's own):
  a title bar's face from `PP_ACTIVETEXTBGNDCOLOR` / `PP_INACTIVETEXTBGNDCOLOR` first and `PP_ACTIVECOLOR` / `PP_INACTIVECOLOR` after them; inheritance from the frame and its owners as for other attributes; `PP_MENUDISABLEDBGNDCOLOR` not drawn (a disabled item keeps the menu's face).
- **Title-bar and menu fonts** (`pm_types.rs` `title_face` / `menu_face`, 2026-12-08, Warpine's own):
  a title bar's and a menu's `PP_FONTNAMESIZE` change their faces but not the bars' or the rows' heights, so a larger font is drawn at most 18 pels (title) or 16 pels (menu) high; a pop-up menu's rows grow instead, as high as its face's line (at most 64 pels, never below 16); a pop-up menu's colours are inherited from its owner as a menu bar's are.
- **Slider and value set colours** (`pm_slider.rs` `SliderColors`, `pm_valueset.rs`, 2026-12-08, Warpine's own):
  Warpine draws one-pel tick marks, so a slider's ticks take `PP_BORDER2DARKCOLOR` alone; the value set's "default border" (`PP_HILITEBACKGROUNDCOLOR` in the PM Guide's table) taken as its selection box; the colours inherited from the owner as other controls' are.
- **Slider edges** (`mod.rs` `edged_box` / `raised_box_edged`, 2026-12-08, Warpine's own):
  a slider's `PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR` taken as its shaft's (sunken) and arm's (raised) 3D edges, and `PP_BORDER2LIGHTCOLOR` as a light pel beside each tick, as the PM Guide's table gives only "light border" and "light tick mark"; a slider without them keeps its flat edges.
- **Value set owner drawing** (`pm_valueset.rs` `Layout::surrounding`, `VsPart`, 2026-12-08, Warpine's own):
  the PM Reference's value set `WM_DRAWITEM` says when the owner is asked for the surrounding and an item's background but not the rectangles or the order:
  the surrounding as two strips (the top one the whole width inside the border, the right one the grid's height), one call each; the background as the grid; an item's background as its cell with the emphasis room;
  the calls in the order surrounding, background, then for each item its background and the item; `fsState` as the low word of the window style; a grid taller than the window keeping its top rows in it.
- **Queues between processes** (`queue_remote.rs`, 2026-12-08, Warpine's own; ADR-0172):
  found across the whole session directory; at most 1024 named queues, 64 writers per owner, a 5-s wait for the owner's answer, names of at most 260 bytes; `DosQueryQueue` allowed on another process's queue.
- **The screen group's signal focus** (`signals.rs` `record_signal_focus`, `terminal_signal`, Warpine's own, ADR-0093):
  the screen group taken as the host process group; the focus held while the count is above 0; a holder that ended (another start time) counting as none; a Ctrl+C typed to another process of the group sent on to the holder.
- **Writes to host pipes** (`doscalls.rs` `write_fd_steps`, Warpine's own, ADR-0035):
  a signal after some bytes of an anonymous pipe's `DosWrite` ends it short with that count; the console's output to a host pipe finishes unless the process ends.
- **Programs and the Window List** (ADR-0249, round 8b):
  `PMERR_DOS_ERROR` for a program that is not there; `WinTerminateApp` of a program that has ended succeeding; another program's window not checked for being a frame;
  `WinSwitchToProgram` allowed to a program that is not in front (the page forbids it, and `PMERR_NOT_PERMITTED_TO_CAUSE_SWITCH` is in no header, nor is `PMERR_INV_SWITCH_LIST_ENTRY_HANDLE`).
- **What a drag's pages leave open** (ADR-0249, round 8b):
  `PMERR_ALREADY_DRAGGING` while another window has the mouse; `DrgReleasePS` still working once the drag has ended; no `DM_DRAGOVERNOTIFY` in a lazy drag.
- **Lazy drag** (`pm_lazydrag.rs`, Warpine's own, ADR-0045):
  `WM_PICKUP`'s mp1 as two `SHORT`s; the button-2 press and release making `WM_PICKUP` or a drop reach no window; only button 2 picks up and drops; the first `DM_DRAGOVER` sent at once from where the pointer is;
  a drop key over a window whose last reply was not `DOR_DROP` ignored (the drag goes on); `DrgLazyDrop` dropping without asking the window and refusing operations other than `DO_DEFAULT` / `DO_COPY` / `DO_MOVE` / `DO_LINK`;
  `DrgDrag` and `DrgLazyDrag` refusing each other (`PMERR_ALREADY_DRAGGING`); `DrgCancelLazyDrag` and `DrgLazyDrop` without a lazy drag failing with `PMERR_NOT_DRAGGING`; the pointer's picture; the `DRAGIMAGE`s not shown.
- **The container's lazy drag** (ADR-0045): `CN_DROPNOTIFY` in place of `CN_DROP` (not after it); its `hwndTarget` the container itself; `CRA_PICKED` kept but not drawn; `WM_PICKUP` to a container answered TRUE.
- **`ERRINFO`'s message** (2026-12-09): the first-level message `WRPnnnns` — the product identifier `WRP`, the `PMERR_*` code in four hex digits, `E` for a severity the high word does not name; no binary data (`offBinaryData` 0).
- **Picture push buttons** (2026-12-09):
  where a `BS_ICON` / `BS_MINIICON` / `BS_BITMAP` picture sits (centred, 4 pels in; above the text with `BS_TEXT`), its sizes (32 and 16 pels, a bit map its own), a larger picture shrunk and a smaller one not enlarged, the picture stippled when disabled; `BS_NOBORDER`'s face darker while held down.
- **The MLE's undo history** (ADR-0174, 2026-12-09, Warpine's own):
  the messages `MLM_WRPSETUNDOLEVELS` … `MLM_WRPQUERYREDO` at 0x0FB2–0x0FB5, 1 to 1000 levels, 64 MiB of text, whole-text snapshots, the oldest dropped first; OS/2's single level the default.
- **`so_cancel` and the socket list** (ADR-0173): a call that does not wait leaves `so_cancel`'s mark for a later one; `addsockettolist` / `removesocketfromlist` only record the calls (a socket stays its process's).
- **Sockets' waits** (ADR-0251):
  an accepted socket with the listening one's blocking mode and time limits; a time limit holding for each wait of a call, and not for `connect`; a blocking `connect` on a socket already connecting waiting for that connection; `MSG_WAITALL` meaning nothing for a datagram, with `MSG_PEEK` or `MSG_OOB`, or where the call does not wait;
  `soclose` with `SO_LINGER` waiting on a blocking socket only; `SO_RCVLOWAT` looked at every 10 ms;
  each error marked `own` in `targets/call_errors.toml`; a WE program's `EBADF` for a number that is no socket.
- **Capital export names** (ADR-0173): TCP32DLL's names found in any case like SO32DLL's (only SO32DLL's capitals are shown by a source, APR).
- **`recvmsg` / `sendmsg`** (ADR-0173): no access rights (`SOCEOPNOTSUPP` for a send with some, 0 received); 4.21's `iovec` updates for 4.0's calls; 1024 `iovec`s and 16 MB a call, as for `readv` / `writev`.
- **Pull-downs as wide as their items** (2026-12-09):
  at least 120 pels; the room around a text item (9 pels before the label, 12 between label and key text, 4 and 14 after); an owner-drawn item's width from `WM_MEASUREITEM`'s `rclItem.xRight`, the widest of a pull-down's kept; the owner draws at the pull-down's width.
- **`GpiQueryCharBox` before `GpiSetCharBox`** (2026-12-09): the current font's `lEmInc` × `lEmHeight` (Warpine's maximum character width and line height).
- **`DosQueryMemState` / `DosDumpProcess`** (2026-12-09):
  committed pages `PAG_PRESENT | PAG_SWAPPABLE`, others `PAG_NPOUT`, the run of like pages as the size; process dumps off until `DDP_ENABLEPROCDUMP`, only the own process, the drive unused, a dump being Warpine's crash report, with the code of the caller.
- **Drop help** (`pm_drag.rs` `post_drop_help`, `builtin_drop_help`, 2026-12-08, Warpine's own):
  the PM Reference says `DM_DROPHELP` is posted to the target when F1 is pressed and the drag is cancelled; Warpine first sends the target `DM_DRAGLEAVE`, as Esc does (which does not wait for a target that never answers), and posts `DM_DROPHELP` once the drag has ended;
  the target is the window under the pointer whether or not it accepted the drop; in the same program the `DRAGINFO` is freed by the second of the source and the target to free it;
  another program is handed it by a `WinCall::Drag` its link thread answers by posting; a container's or value set's owner is told after the message is read, and the `DRAGINFO` freed then;
  `CNRDRAGINFO.pRecord` / `VSDRAGINFO`'s item from the `DRAGINFO`'s drop point.
- **The font dialog's owner-drawn preview** (`pm_fontdlg.rs` `font_dlg_sample_drawn`, 2026-12-08, Warpine's own):
  `WM_DRAWITEM` to the owner after Warpine drew the sample, on every paint of it, `fsState` / `fsAttribute` / `idItem` / `hItem` 0 (reserved); `flStyleMask` read for the emphasis bits only and written back with them and bold and italic (the style list always names them); a `CLR_NOINDEX` foreground drawn in the default text colour.
- **The keyboard's pop-up menu and begin-drag keys** (`pm_input.rs` `is_system_key`, `pm_sysvalue.rs`, 2026-12-08, Warpine's own):
  the PM Reference documents `SV_CONTEXTMENUKB` and `SV_BEGINDRAGKB` (a `VK_*` key, `KC_*` in the high word) but not their defaults:
  Shift+F10 and no begin-drag key (CUA gives keyboard dragging no key Warpine could cite); the shift keys must match exactly, Ctrl / Alt / Shift only; both settable to any such value.
- **Container rows and fonts** (`pm_container.rs` `text_line_h`, 2026-12-08, Warpine's own):
  a row (and the title bands, and each line of an icon view's label, with the arranged rows and default grid squares) as high as the container's `PP_FONTNAMESIZE` line, a smaller face keeping the system font's 16 pels.
- **Moving an embedded dialog** (`pm_dialog.rs` `embedded_title_drag`, `embedded_key_move_char`, Warpine's own, ADR-0069):
  by `WinDefDlgProc` on button 1 in its title bar, kept inside its parent so that its title bar stays in reach; with the keyboard after `SC_MOVE`, 8 pels an arrow, Enter keeping and Esc undoing it, the dialog holding the focus meanwhile and other keys swallowed.
- **An embedded dialog's system menu and Close button** (`pm_dialog.rs` `title_buttons`, `embedded_system_menu`, Warpine's own, ADR-0069):
  with `FCF_SYSMENU` its title bar has the system-menu icon at the left and a Close button at the right (a frame has Close always), no minimize, maximize or hide buttons whatever its flags;
  the menu hangs below the icon, holds a frame's window items with only Move and Close usable (Close greyed when disabled for the dialog) and no Window list, and posts its choice to the dialog as `WM_SYSCOMMAND(SC_*, CMDSRC_MENU)`;
  Close posts `WM_SYSCOMMAND(SC_CLOSE, CMDSRC_PUSHBUTTON)`; `SC_SYSMENU` opens the menu with Move highlighted when it came from the keyboard; Alt+Space and Shift+Esc still open the frame's system menu around it.
- **Help picture links and `fit`** (`ipf_file.rs` `art_link`, `pm_helpview.rs` `image_box`, Warpine's own, ADR-0146):
  hot spots in the bitmap's pels from its lower-left corner, the first matching one winning; `fit` keeping proportions, filling the text's width or the view's height and centring; a selected picture link outlined with dots; a run-in picture's height covered by rows counted at the system font's height, empty rows filling what text does not; at most 256 links a picture.
- **`WC_MENU` dialog items** (`pm_dlgbuild.rs` `create_dialog`, 2026-12-08, Warpine's own):
  a dialog template's `WC_MENU` item is a menu built from the menu template in its control data, as the PM Reference says `WinCreateWindow`'s `pCtlData` is; the Reference says nothing of templates.
  Control data is kept up to 16 KB per item (`MAX_DLG_CTL_DATA`).
- **MLE overflow for messages** (`pm_mle.rs` `mle_change_fits`, `mle_undo`, `pm_controls.rs` `edit_clipboard`, 2026-12-08, Warpine's own):
  the PM Reference's `MLN_OVERFLOW` page names the messages and says a font, tab stop or word-wrap change "is rejected", not when the owner hears or what a text change does:
  Warpine refuses a text change too, and tells the owner before the message returns;
  a change is refused only when the text passes a limited dimension further than before; `MLM_CLEAR` counted with `MLM_CUT`;
  `MLM_INSERT` and `MLM_SEARCH`'s change-all not checked against the rectangle (the page does not name them);
  the refused undo keeping its step; `MLFEFR_RESIZE` never sent (a rectangle following the window has no limits in Warpine).
- **MLE tabs, fonts and colours** (`pm_mle.rs`, `pm_controls.rs`, 2026-12-08, Warpine's own):
  the Tab key typing a tab into an MLE without `MLS_IGNORETAB` (the PM guide says only that with it the MLE passes the key to its owner); tab stops counted from each row's start;
  `MLM_SETFONT` and the colour messages kept as the MLE's presentation parameters, without `WM_PRESPARAMCHANGED`; `MLM_SETFONT`'s size as the one whose line is nearest `lMaxBaselineExt`;
  `MLM_QUERYFONT`'s system font as IBM Plex Sans at 10 points; an RGB colour answered in `MLE_INDEX` mode as the `CLR_*` index of the same colour, else `CLR_DEFAULT`;
  rows as high as a larger font's line plus the system font's leading, a smaller font keeping the system rows;
  `MLN_PIXVERTOVERFLOW` / `MLN_PIXHORZOVERFLOW` for typing, Shift+Del and Shift+Ins (`MLN_OVERFLOW` for messages), a key retried once after the owner's TRUE (refused without another notification should it overflow again);
  the caret's pel left out of a line's width.
- **The MLE's transfers and formats** (`pm_mle.rs`, 2026-12-07, Warpine's own reading of the PM Reference):
  `MLM_EXPORT`'s and the `MLM_QUERYFORMAT*` counts in bytes of the window's codepage (positions stay in characters); line ends kept as imported (CR LF or LF), soft breaks marked only in `MLFIE_WINFMT`;
  `MLM_IMPORT` keeping the selection on its text; the default tab interval (64 pels); `MLM_DISABLEREFRESH` as `WinEnableWindowUpdate(FALSE)` on the MLE, not counted;
  `MLM_QUERYFORMATRECT` giving the text area and `MLFFMTRECT_MATCHWINDOW` when no rectangle was set; `MLFFMTRECT_LIMITVERT` not enforced.
- **Warp 3 controls** (ADR-0149):
  the pressed look of push, check and radio buttons; a coloured (`PP_BORDERCOLOR`) group box drawn as one line, not etched; containers', entry fields' and MLEs' selections in the list box's dark grey; the stipple's phase (a checkerboard fixed to the surface); spin-button and slider arrows kept as triangles; the title's 11-pel gap and the drop-down symbol measured from one screenshot each.
- **Calls into the guest nested too deep** (ADR-0026):
  at most 512 host frames a thread (`MAX_FRAME_NESTING`); a call past it is skipped and returns 0:
  `WinSendMsg` 0, `_DLL_InitTerm` 0 (the load fails), an exception handler `XCPT_CONTINUE_SEARCH`, `WM_CREATE` / `WM_MINMAXFRAME` as if the procedure returned 0; a modal dialog loop at the limit ends with `DID_ERROR` (`MBID_ERROR` for a message box), as no dialog procedure could dismiss it.
  OS/2 limits this through the thread's stack and documents no such limit.
- **PM bounds**:
  1024 bytes of window words for frames and the built-in classes (`MAX_UNKNOWN_WINDOW_DATA`, past it `PMERR_PARAMETER_OUT_OF_RANGE`; `pm_error_test` checks only an index far out of range, not where the bound lies);
  1 MiB of strings, presentation parameters and control data per dialog template (`MAX_DLG_TEMPLATE_BYTES`, what is past it read as empty), a `cch` of 0 reading at most 65535 bytes;
  1 M rectangles of regions per process (`MAX_TOTAL_REGION_RECTS`), and for scan conversion 4 M spans (`MAX_RASTER_SPANS`), 64 M steps (`MAX_RASTER_STEPS`) and a brush of at most `MAX_BOUNDARY` (32768), past which `PMERR_INSUFFICIENT_MEMORY`;
  per help panel 4 MiB of text (`MAX_PANEL_TEXT`), per page 16 M pels of pictures (`MAX_PAGE_PELS`), per viewer's history 32 M pels (`MAX_HISTORY_PELS`; older pages show their text alone).
- **A lazy drag cut short** (ADR-0045):
  one whose source window is destroyed ends without `DM_DROPNOTIFY` (`DM_DRAGLEAVE` to a target that survives); one whose `DRAGINFO` is freed ends without `DM_DRAGLEAVE`; `DrgReallocDraginfo` carries the drag to the new `DRAGINFO`.
- **The desktop server and packages** (ADR-0169):
  a client whose `Hello` carries no namespace, or another than the server's, is confined; without its own namespace the server confines by `Confine` only.
  The pointer capture goes only to the active client or the one holding a button, for every program.
  A package holds at most 1024 atoms (`MAX_CONFINED_ATOMS`) and 8192 drag string handles (`MAX_CONFINED_STRINGS`), past which `PMERR_HEAP_OUT_OF_MEMORY` / `PMERR_INSUFFICIENT_MEMORY`, deletes only its own (`PMERR_INVALID_ATOM`;
  integer atoms anyone's), and loses them when its last client leaves, each name only while its handle still names the same text, so uses other programs deleted and names that took the handle since are left alone (an unconfined program's stay, as in PM).
  A confined client gets the clipboard only while it is active, and again each time it becomes active. A package's process becomes active by itself only once:
  its first report of an active window within 5 s of its `Hello`, if no click or key went to another program since.
  Once for each start of the package, however many connections it makes.
  At most 128 connections a package and 512 for all of them; clients whose namespace is not known share one holder's limits.
  Otherwise only by the user's click or key, or another program's activating call. Warpine's choice. A refused report is answered with `Deactivate`.
  Its pointer capture and pop-up overlay go once it is neither active nor holding a button.

- **Windows, sends and captures** (ADR-0249, decisions 1 and 2):
  - `WinQueryCapture` gives NULLHANDLE for a capture of another thread; `WinSetCapture` that fails for another holder leaves no error; between programs only the server refuses, the call still answers TRUE, and the program gets the pointer after the holder if it is the active one then; Ctrl+Alt+Esc ends a capture;
  - a bad template of `WinCreateDlg` is `PMERR_INVALID_PARAMETERS`; icons are shown within ±2^24 pels; a refused message of another program answers 0, and posting one fails;
  - a thread that waits for its send also runs messages sent to it; the error of a built-in window goes to the sender; messages run in a semaphore wait do not lengthen its time; `WM_QUIT` passes every filter;
  - any window or NULLHANDLE is taken as the desktop argument of the calls that only want one; an id of -1 is 0xFFFF; `WinCpTranslateString` still writes what fits; system value numbers without a name are accepted; memory reserved but not committed reads as zeros;
  - every `own` and `unsaid` entry of `targets/call_errors.toml`.
- **Focus and activation** (ADR-0249, decision 3):
  - Warpine sends the messages after `WM_FOCUSCHANGE` itself, whatever a procedure does with that one; `WinQueryFocus` and `WinQueryActiveWindow` give the new state during all of them; two changes in one call are told as one;
  - a frame remembers which of its windows had the focus; a press beside a control forgets it; a hidden or disabled frame is not activated by `WinSetFocus`; a new frame or dialog is told after `WM_CREATE` / `WM_INITDLG`;
  - a change made by another call than `WinSetFocus` or `WinFocusChange` is posted to another thread's windows; a window of another frame owned by the selected one keeps the selection.
- **What is made of clicks, moves and keys** (ADR-0249, decision 3):
  - the times and areas of a click, a motion and a chord, and which message is assigned to what at the start; a chord asks for no pop-up menu; the pop-up menu is asked for at button 2's release, before `WM_BUTTON2CLICK`; `WM_CONTEXTMENU`'s `fPointer` as its page has it literally;
  - what a program sets holds for that program only; values kept without effect:
    the sounds' frequencies, `SV_SETLIGHTS`, `SV_EXTRAKEYBEEP`, `SV_PRINTSCREEN`, `SV_LOCKSTARTINPUT`, `SV_TASKLISTMOUSEACCESS`, `SV_MONOICONS`, `SV_ALTMNEMONIC`, `SV_KBDALTERED`, `SV_CONTEXTHELP(KB)`; the sizing border's cannot be set;
  - a made message that a filter keeps out is read after the reader's own; a frame is activated at the press, before its procedure sees it;
  - a release carries its character without `KC_CHAR` (none for one of several UTF-8 bytes); a key waits up to 20 ms for its text; `KC_DEADKEY`, `KC_COMPOSITE` and `KC_INVALIDCOMP` are never set.
- **General messages and styles** (ADR-0249, addendum 2027-01-02):
  - visible regions:
    what lies over a frame takes nothing from them, as each window on the desktop has its own picture; both messages come after the change; a region that moved on the screen counts as changed; `WinQueryVisibleRegion` ignores a locked window's lock;
  - control colours:
    a thread's end with its message queue; a wrong index, type or value changes nothing, `CLR_ERROR` is taken; what the two calls answer; where two colours share a presentation parameter a window takes the one that holds for it; a package sets its own programs' only;
  - `WM_NEXTMENU`: the next menu opens at its first item, or its last one when the keys went past the beginning; without another menu the keys go round in the bar; only a frame's menu bar and system menu are entered;
  - `WM_QUERYCONVERTPOS`: an MLE answers as an entry field, a field without a cursor gives its left edge; `WM_SETHELPINFO` with 0 takes the help instance away;
  - journals: a queue's status is recorded with both words in mp2; what was played holds until another is played or the playback ends, its "since the last call" part once; a mapped button holds in the process;
  - `SC_NEXT` goes round in the Window List, `SC_NEXTFRAME` and `SC_NEXTWINDOW` among the program's own frames, to the one at the bottom.
- **Queues, timers and accelerators** (ADR-0249, decision 3):
  - the errors of refused hooks, of `WinDispatchMsg` and of `WinSetAccelTable`; input a program posts is `QS_POSTMSG`; `WM_SEMn` merged keeps the time of the first; `QWL_HMQ` of another program's window also names that program;
  - a frame's procedure that answers FALSE to `WM_TRANSLATEACCEL` ends the search, another window's FALSE goes on to its parent, at most 64 of them; the system's accelerators are part of the frame's default;
  - `WM_MOUSEMOVE` does not follow a `WinSetFocus`; `DDEPM_RETRY` changes nothing; `WM_TRANSLATEACCEL` is not sent in the loops of modal dialogs and menus; a full queue leaves no error.
- **Painting** (ADR-0249, decision 4):
  - at most 65536 bytes of window words and 16384 presentation spaces a program; an owner that would close a circle is refused; `WinEnableWindowUpdate(TRUE)` shows a hidden frame;
  - `WS_PARENTCLIP`, `PSF_PARENTCLIP` and `PSF_LOCKWINDOWUPDATE` change nothing; a child's picture that scrolled away counts as uncovered; the tracking rectangle does not scroll;
  - `WinLockWindowUpdate` does not wait: a second lock gets FALSE; `WinValidateRect` of what became invalid in the same call has no effect; `WM_ERASEBACKGROUND`'s presentation space is in client coordinates;
  - a monochrome bitmap keeps no colours of its own: 1 bits are the pels that are not black; `DP_HALFTONED` leaves out every other pel, whatever its colour;
  - a standard window's client made with style 0 counts as visible.
- **Placing windows** (ADR-0249, decision 4):
  - built-in controls, other programs' windows, a frame's client and what the user drags are not asked `WM_ADJUSTWINDOWPOS`; a frame without a procedure of its own is asked and told nothing itself, its client hears `WM_SHOW`; a subclassed frame is not asked `WM_CALCVALIDRECTS`;
  - `WM_WINDOWPOSCHANGED` comes before `WM_MOVE`; `WM_ADJUSTFRAMEPOS` and `WM_OWNERPOSCHANGE` are not sent; `WM_ADJUSTWINDOWPOS` carries the `SWP` as the caller filled it;
  - an answer of 0 with rectangles moves the picture from the bottom-left corners; a child's picture under another window is painted again instead of moved;
  - `WinStartApp`'s place counts also without `FCF_SHELLPOSITION`; a visible frame never sized gets the shell's place (`place_unplaced`).
- **Making windows, and frames** (ADR-0249, decision 4):
  - at most 32 built-in windows pass one message on; at the frame stay `WM_CHAR`, buttons, gestures, input methods, `DM_*`, Warpine's own and the dialogs' messages; the rest goes to the client (`HM_*` by the example of `DdfInitialize`);
  - `WM_FORMATFRAME` is asked of a client only for `WM_UPDATEFRAME`; `WM_SETBORDERSIZE` is refused; `FI_OWNERHIDE` means that the frame has an owner; `hwndInsertBehind` 0 is the top;
  - a window that another thread made hears `WM_DESTROY` on the thread that destroys its parent or owner;
  - a window counts as visible during its `WM_CREATE`; a client whose frame has no size hears no `WM_SIZE`, one the shell placed hears it after `WM_CREATE`;
  - the first `WinShowWindow` of a new frame activates it, `SWP_SHOW` without `SWP_ACTIVATE` only where its program has no active frame;
  - `QW_NEXTTOP` ends with 0, `QW_FRAMEOWNER` is 0 without one, other programs' frames count as unowned; a class name may be an atom; `WinRegisterClass` refuses PM's own names and `#n`; a frame without a title has an empty entry in the Window List.
- **The clipboard** (ADR-0249, decision 5):
  - the thread that opened it closes it, nested opens are not counted; `WinCloseClipbrd` of what is not open is FALSE; reading and setting without opening is allowed while nobody has it open; an open or close by a program that is just rendering does nothing;
  - `WinEmptyClipbrd` ends the ownership; the viewer hears neither of rendering nor of emptying an empty clipboard; `WM_PAINTCLIPBOARD` and its like are the viewer program's to send;
  - at most 64 formats, 256 MB each and 512 MB together; numbers of a program's own formats are handed on as they are; the memory given is freed only as the base of an unnamed shared block;
  - the host gets text only:
    once closed, rendered, up to 16 MB; the built-in controls wait at most 1 s for it; a copy on the host while a program has it open counts once it is closed; formats other than text are lost when the server dies; a package's inactive program gets FALSE.
- **System pictures and pointers** (ADR-0249, decision 8):
  - `WinGetSysBitmap`: the sizes, two colours for the menus' marks, the sheet of `SBMP_CHECKBOXES`, today's pictures for `SBMP_OLD_*`, none for `SBMP_BTNCORNERS`;
  - `WinLockVisRegions` holds the program's own threads only, for the calls that create, destroy, place, show, hide or re-parent a window, and not while another thread answers a message of the one that locked; an unlock by another thread is FALSE without an error;
  - `WinQueryPointerInfo`'s bitmaps are the pointer's; pels that invert the screen come back black; a larger picture is kept beside the 32 pels for sharp displays, at most 128 pels a side; the hot spot is stretched with the picture;
  - `WinGetScreenPS` shows nothing; `WinDestroyAtomTable(NULLHANDLE)` does nothing, and answers so.
- **What controls tell** (ADR-0249, decision 7):
  - the owner hears it once the message is handled, not in its middle; an owner in another thread is waited for, but for gains and losses of the focus, which are posted;
  - what nobody's call caused, or an owner without a procedure, is posted, as is what goes past 4096 at once; combination boxes and spin buttons hear their own parts at once;
  - a text the program sets is told once, and only when it is another one.
- **Dialogs** (ADR-0249, decision 6):
  - a hidden dialog becomes active when it is first shown, and a focus set in it before is kept until then; a dialog with an item of an unknown class is not made;
  - `WinDeleteProcedure` is TRUE only for what `WinLoadProcedure` gave; a template's control data is the 32-bit one for every program;
  - substitution: once the result is full nothing more is asked, a cut never splits a two-byte character, another program's window is refused, an item's text is at most 256 characters then and is asked for before the item is made.
- **Menus** (ADR-0249, decision 6):
  - a menu given as a submenu is taken itself only when it stands alone and its item's id is unique in the menu, else copied; `MIS_SUBMENU` with no menu's handle is `MIT_ERROR`;
  - of two items with one id, the one that is left keeps the submenu's window;
  - an empty menu for `WinCreateMenu(NULL)`; `PMERR_RESOURCE_NOT_FOUND` for a menu id past 16 bits; `MIS_STATIC` cannot be selected; a byte 0x08 in a text sets the rest to the right, as a tab does;
  - Alt with a letter is tried after the frame's and the queue's accelerators and before the system's; in a pull-down opened by the pointer the first Down, Up or Enter only shows where the keys are;
  - `MM_SELECTITEM` with the dismiss flag chooses only an enabled command; a command on the bar tells `WM_INITMENU`, `WM_MENUSELECT`, `WM_MENUEND`; after `MM_ENDMENUMODE` with FALSE the pull-down stays for the pointer or `usresumemenu`;
  - `PU_MOUSEBUTTON2DOWN` and `3DOWN` mean the button that chooses; a double click on a menu is a press.
- **How menus look** (ADR-0249, decision 7; the pages name the styles, not the measures):
  - the lines between columns and before the buttons, the room around a bitmap, all rows of a menu as high as its highest item; an item higher than 256 pels is cut;
  - Right and Left go to the nearest row of the next column, and leave the menu from the last; a button is reached by its letter or the pointer;
  - a group ends at a separator or the next `MIS_GROUP`; `MIS_SINGLE` checks the item before its command is posted; `MIS_MULTMENU` does nothing;
  - a bitmap a template names stays loaded for the process, one for each resource, and `MM_DELETEITEM` does not delete it; a missing one leaves the text; `WinCreateMenu` loads none, as it has no module;
  - an owner that returns FALSE gets its item drawn as text.
- **`CMA_ARRANGESELECTED`** (ADR-0249): the first icon's upper-left corner comes to the pointer, the others follow as far apart as in the standard arrangement, in the grid view in the next squares that are available, occupied or not;
  a press outside the icons' area moves nothing; FALSE without a selected record, outside the icon view and while another window has the capture.
- **A notebook's list of pages** (ADR-0249): the top page is checked; a page without any text has an empty row.
- **Boxes and standard dialogs** (ADR-0249, decision 6):
  - `PMERR_NO_MSG_QUEUE` for a message box without a queue, the default button where no box can be shown;
  - the ids 256 and 300 are set on the built-in dialogs, a `FDS_CUSTOM` / `FNTS_CUSTOM` one keeps its template's; the end of a modeless one is posted;
  - a changed family name counts only when it is offered, a changed size only when it is a size.
- **Buttons and static controls** (ADR-0249, decision 7):
  - `BN_DBLCLICKED` comes at the second release, from user and radio buttons only; a check box is clicked twice, a push button commands twice;
  - `BM_SETCHECK` with 2 on a button of two states checks it; a user button keeps its state, `BM_QUERYCHECK` is 0 all the same;
  - the margins of an autosized button; a button and an entry field keep their bottom-left corner as they change size, a static control its top-left one;
  - `SM_SETHANDLE` answers the handle now shown, and leaves the picture for a wrong one (`PMERR_INVALID_HPTR`, `PMERR_INV_HBITMAP`); a new text beats its picture; a resource has one handle however often it is named;
  - a picture's number given as bytes is kept as "#n" in the text; "#n" of a resource that is not there is drawn as text on a button.
- **Entry fields** (ADR-0249, decision 7):
  - `EM_COPY` and `EM_CUT` with nothing selected, or of a password, are FALSE, `EM_CLEAR` is TRUE; `EM_PASTE` of an empty clipboard is FALSE and leaves the selection;
  - a limit of 0 or below is none, and counts bytes in the queue's codepage; a text set is cut at it, one given at the creation is not; `EN_OVERFLOW` comes once a try, for `EM_PASTE` too;
  - reading the text (`WinQueryWindowText`, its length, the calls on dialog items) also clears what `EM_QUERYCHANGED` tells;
  - what `EM_SETFIRSTCHAR` shows stays until the caret or the text moves; without `ES_AUTOSCROLL` the field still follows the caret, just far enough;
  - `ES_AUTOTAB` gives the owner a Tab key when the limit is reached at the end of the text;
  - in the UTF-8 codepage a double-byte character is a wide one; what is pasted or set loses the characters an `ES_SBCS` or `ES_DBCS` field does not take, without a sound;
  - overtyping:
    the Insert key is taken by the field with the focus; a line under the character to be replaced shows the mode, in an MLE too, whose page has that character selected; `EM_SETINSERTMODE` and the key set the system's mode (`SV_INSERTMODE`).
- **List and combination boxes** (ADR-0249, decision 7):
  - an item put at the place after the last is appended, past it is `LIT_ERROR`; NULL is an empty text; items equal in the collating order go behind those there; `LM_INSERTMULTITEMS` stops at the first text it cannot read; a search in an empty list is `LIT_NONE`;
  - `LM_SELECTITEM` to a combination box does not drop its list, against its page;
  - a field is completed to the first item that begins so, whatever its case, never past the limit, and the list's selection stays; `CBN_ENTER` comes after the list closed; when the item shown is deleted, the list's top item takes its place;
  - `WM_MEASUREITEM` is sent once for many items put in together;
  - with `LS_HORZSCROLL` the scroll bar is always there; a line is 8 pels, a page the view's width, and the arrow keys do not scroll sideways; `CBN_LBSCROLL` is told for up and down, too; without `LS_NOADJUSTPOS` a list box keeps its size and draws whole items only.
- **MLEs and spin buttons** (ADR-0249, decision 7):
  - points count characters, a line break as one (two when it came as CR LF with `MLFIE_NOTRANS`), limits bytes; `MLM_FORMAT` with a wrong format answers the one that stays; tab stops from 1 to 32767; `MLM_INSERT` past the limit inserts nothing;
  - `MLM_SEARCH` with a stop not after the start goes round the end, a match across it is not found; change all writes the end into `iptStart` and leaves the caret at its text;
  - Page Up and Page Down move the caret too; a word is what stands between spaces, Chinese and Japanese too; a double click ends the drag; while drawing is off, keys and clicks beep (`WA_WARNING`) and are dropped;
  - a spin button's limit of 0 is 255; zeros fill it up to its limit, at most 11; a string twice in its array keeps the index; letters pasted into a numeric one are dropped; its limits at the creation count only when low is below high, and nobody is told of them then;
  - `MLN_MARGIN`:
    the margins are as wide as the text's inset, a drag that began in the text asks nothing; `MLN_SEARCHPAUSE` comes every 65536 characters, in a text past a million after every sixteenth of it; where it stopped is given far enough back for a match that began before;
  - `MLM_QUERYUNDO` names the nearest of the page's operations (`MLM_INSERT` as `WM_CHAR`, an import as `MLM_PASTE`); a text above 32 MB is not kept to be undone (`MLN_UNDOOVERFLOW`); the numbers of `MLFCPBD_*`, which no public header has;
  - `SPBS_FASTSPIN` steps twice as far every two seconds; `SBS_THUMBSIZE` and `SBS_AUTOSIZE` both let `SBCDATA` give the slider's size; the parts of a disabled combination box or spin button are disabled.
- **The system-modal window and physical input** (ADR-0249, decision 3):
  - a hidden or minimized one holds nothing until it is shown; the active window stays when it is set; the focus cannot be set outside it; a message box keeps the state against an activation and gives it back; the frame of one that is a child is not moved or closed by the user;
  - another program's window is `PMERR_INVALID_HWND`; NULLHANDLE by a program that holds nothing changes nothing in the session; where the server refuses, the call answers TRUE and the state holds within the program; a capture outside the window counts for nothing;
  - with physical input off, what Warpine draws of a frame still works, and `WinGetPhysKeyState` goes on; the keyboard table counts at once for the caller's queue, for the program's others with their next input;
  - `MQINFO.cmsgs` is the real bound of 4096; `WinCancelShutdown` takes out every `WM_QUIT`, as the end of the session sends none; the object window is each program's own; `WinSetErrorInfo` of a WE program does not look at what follows its flags.

## Kernel and processes

- **`DosQueryFSAttach`**:
  the character devices and their order (`CON`, `KBD$`, `SCREEN$`, `NUL`), their names given and taken with `\DEV\`, no file system name for them; `ERROR_NO_MORE_ITEMS` for a place past a list's end and for place 0 (the reference lists the code without saying when); `ERROR_INVALID_DRIVE` for a name that is no drive or device.
- **A resource past its object** (Warpine's own):
  a module whose resource table gives a resource an offset and size past its object's bytes (its virtual size or its pages, whichever is more), or an object it does not have, is refused whole when it loads:
  a program does not start, and a DLL fails with `ERROR_BAD_EXE_FORMAT` (193).
  The LX format's description gives the table's fields, not what OS/2 does with such an entry.
- **Searches and directory removal**:
  a reused search is ended before the new one starts, also when that fails; new handles are the lowest free number from 2; `DosDeleteDir` of a drive's root is `ERROR_ACCESS_DENIED`; a lock taken through a read-only handle is a shared lock, so it does not stop other handles' reads.
- **Devices opened by `DosOpen`**:
  `CON` opened read-only is the keyboard, otherwise the screen; `CLOCK$` is refused with `ERROR_ACCESS_DENIED`; the action reported is `FILE_EXISTED`; `NUL`'s device attribute word is 4 (`DEV_NUL`) without the character-device bit, like the console's 3.
- **The host's sleep, clock and time zone** (ADR-0222):
  waits, timers and millisecond counters count only the time the machine is awake and never jump; a periodic timer does not make up for ticks missed; dates follow the host's clock and time zone at each call, a date the program set jumping along; no message tells of a change.
- **Session services that die** (ADR-0223), Warpine's own throughout:
  a waiting call gets an error and is not sent again; the service manager and the Shell go back on a new bus, after 1 to 60 s when buses do not last; a service whose end nobody saw counts as failed; a program with a session service's command line is that service, looked after but not started again.
- **A desktop server that comes back** (ADR-0224), Warpine's own throughout (OS/2's Presentation Manager is no process of its own):
  three deaths within a minute as too many; 15 s to reach the next server; the record written at most each 20 ms, one of up to 64 KB before every handle it gives out; 256 notes kept meanwhile; at most 1 MB of names a package; the clipboard's metafile, unread input and a drag in progress lost.
  Tested with killed servers only.
- **Session clock** (ADR-0039): one offset per session in the shared semaphore segment, seeded by the process that creates the segment; a process without the segment keeps a clock of its own.
- **Queue limits**:
  a queue holds at most 65,536 elements, and `DosWriteQueue` answers `ERROR_QUE_NO_MEMORY` past that (OS/2 bounds a queue by the memory of its element records).
  The reader gets the writer's own address and count, as on OS/2 (a queue belongs to its process, so the address is the reader's too).
- **Reading a queue:**
  `hevSem` that is no event semaphore is `ERROR_INVALID_PARAMETER`; the first one given stays the queue's until it is closed, then another may take its place; `ERROR_QUE_PREV_AT_END` also from a peek that may wait.
- **Named pipes** (what the reference leaves open or says twice):
  - `DosResetBuffer` whose reader closes without reading all is `ERROR_DISCARDED`, and `ERROR_PIPE_NOT_CONNECTED` when the server disconnects; what one of several programs that share an end took from the connection and did not read counts as read when that program closes the end or ends, and as unread until the connection ends when the host killed it; an anonymous pipe is not waited for;
  - a call that waits on an end whose last handle another thread closes is `ERROR_INVALID_HANDLE` (`DosConnectNPipe`: `ERROR_BAD_PIPE`, as its page says);
  - `DosPeekNPipe` on a server's end without a client succeeds and tells the state, and `DosSetNPipeSem` takes such an end;
  - `DosCallNPipe`'s timeout is `ERROR_INTERRUPT` with every instance in use, `ERROR_PIPE_BUSY` with none that listens;
  - a pipe's muxwait semaphore: every event of its list is posted;
  - a client that left its pipe full can still read what had reached it when the server disconnects it.
- **Exit lists**:
  - the 5 s grace even when a handler continues;
  - a routine that returns, calls `DosExit` or faults counting as `EXLST_EXIT`;
  - `EXLST_EXIT` outside processing → `ERROR_INVALID_FUNCTION`;
  - removing an unlisted routine or adding NULL → `ERROR_INVALID_DATA`;
  - re-adding a routine re-orders it;
  - at most 256 routines;
  - the exception chain emptied before each routine.
- **Files and names** (ADR-0247), beside each `own` and `unsaid` entry of `targets/call_errors.toml`:
  - Sharing:
    a process's own open file does not stop it from asking about or changing the file by name, only from deleting, moving or replacing it, and with several handles open it does not see other programs' either;
    a folder is not moved while this process has a file open in it (others are not asked); on a host file system without locks the modes hold in one process; a file the file portal gives to write only has no marks for others.
  - Opening:
    a missing file with "fail if it is not there" is 2, although the page also has 110; the directory bit in the attributes is ignored; a read-only handle that replaced a file takes no writes; `OPEN_FLAGS_DASD` is 5; a file to be replaced with a range locked by another is 33; a file replaced through the portal keeps its extended attributes.
  - Pointer and size:
    a method other than 0, 1 and 2 is 1, for pipes too; a 32-bit pointer that would pass 4 GB, with a place for it, is 131 and stays; the size of a pipe or a device cannot be set (5); growth past the free space is 112, before anything is written.
  - Locks: a cancelled wait is 95; the same range may be locked twice by one handle; a read-only handle's exclusive lock is shared at the host.
  - Handles:
    a plain call on a protected handle is 5, also `DosDupHandle` onto one and `WrpIoStart`; `DosQueryFileInfo` does not ask for the sharing mode its page wants.
  - Children:
    protected handles, console duplicates and files of a package's own view are not passed; a package started from outside, and a program with a permissions file, get no files; 1024 handles and 100 KB of their names at most; each process locks ranges for itself, so a child cannot use those its parent locked, and lets go of none; when the parent is killed they stay locked until the child ends.
  - Copying:
    5 for an existing target without `DCPY_EXISTING`, for a file onto a folder, from a device, and onto `CLOCK$` or `KBD$`; 267 for a folder onto a file or into itself; an existing folder keeps its own EAs, dates and attributes;
    what the host refuses of dates and attributes is left out; the source is opened denying nobody, the target denying all; a source with a range locked by another is 33; hidden folders of Warpine's own are skipped;
    the host's mode bits come along.
  - Names:
    `:` and the separators refused in a new name; a device's name as a new one is 5; the form of a stand-in (`_`, `~` and four signs from the whole name); one that two files of a folder share opens neither (5); devices Warpine has get stand-ins too, names inside packages do not; a missing file whose name no file can have is 123, also where the page does not list it.
  - `DosEditName`: a path is 123, a short buffer 111, only metalevel 1.
  - Searches and EAs:
    read-only and archived entries are always found (the page contradicts itself); an EA's name has the signs a file's may have (else 254); a new EA keeps the case it is given in; `oError` counts from the list's start; one EA has at most 65,535 bytes, a file's 65,536.
  - Paths: a NULL path is 87, an empty one the current folder; `DosQueryPathInfo` level 5 does not look whether the folders are there.
  - `DosFSCtl`: the order of its checks, and a file system found by the name that `DosQueryFSAttach` gives.
- **Memory and modules** (ADR-0247), beside each `own` and `unsaid` entry of `targets/call_errors.toml`:
  a shared block's committed pages are every holder's, their access each program's own; a shared block is not decommitted (5); an unnamed block that can be neither given nor got, and a named one that could, are 87;
  a module with a path is compared by its file, so that a second module of one name is loaded; `DosFreeModule` of one only imported is 12.
- **Finding and starting programs** (ADR-0247):
  the current folder before `PATH`, folders of the name passed over, for `DosExecPgm`, `DosQueryAppType`, `WinStartApp` and `DosStartSession` alike; a name with a sign that no file may have is 2; a 16-bit program is 193;
  `DosQueryAppType` adds `.EXE`, `DosExecPgm` does not; a file that the program's own handle keeps from reading is not read by name either.
- **Threads and the ends of programs** (ADR-0247):
  - the priority does not reach the host; the order of `DosSetPriority`'s checks (class, delta, scope, process, thread); more than four changes for a program before it looks are lost;
  - `DosKillProcess` ends any program of the session, a package's program only its package's, a confined one's only its children; what an ended child had started is not reached with a tree;
    a program just started is given 10 seconds to take signals;
  - `DosVerifyPidTid` knows of another program only how many threads it has, not their numbers; a NULL place for `DosCreateThread`'s id is accepted; critical sections are allowed in signal and exception handlers; a child that gave no result has -1.
- **Sessions** (ADR-0247), beside the entries of the list:
  - a session's number is the process id of its first program; a relation ends with the process that made it, not with its session;
  - a program without a window yet, or without a desktop, counts as in front, as does everybody while no window is active; a started program that may not be in front is behind all;
  - the order of the checks of `STARTDATA` (length, options, strings); a NULL structure or place is 87; an empty string counts as none; name and parameters have at most 1,024 bytes together;
  - `SSF_CONTROL_NOAUTOCLOSE` keeps only a text window, with "Ended:" in its title; an icon of a text program is not shown; every type of text session is a window;
  - a session that is not selectable is not in the Window List, and is told as hidden by `WinQuerySwitchList`; a selected one without a window yet comes forward when it has one;
  - `DosStopSession` returns before the end, and a program that goes on is ended after 5 seconds; `ERROR_SMG_RETRY_SUB_ALLOC` and `ERROR_SMG_BAD_RESERVE` are never given.
- **List I/O** (`DosListIO` / `DosListIOL`):
  the first entry's error as the result; an entry with neither or both of `LISTIO_READ` / `LISTIO_WRITE` failing alone with `ERROR_INVALID_PARAMETER`; at most 4096 entries; unordered lists run in order.
- **Large files**: a negative size, lock offset or range `ERROR_INVALID_PARAMETER`; `cbFile` / `cbFileAlloc` of 0xFFFFFFFF at the 32-bit levels for a file of 4 GB or more.
- **Extended attribute lists**:
  `DosOpen`'s `EAOP2` set only when the open creates, replaces or truncates the file; `cbList` (levels 2 and 12, `DosFindFirst`) the size of an `FEA2LIST`; entries Warpine writes padded to four bytes;
  a level-3 query whose list does not fit telling the size of all the EAs in `cbList`; EA names matched without regard to case; `DosEnumAttribute` writing `DENA2` (`FEA2` without values) entries, from the toolkit's typedef;
  a pipe taking `DosSetFileInfo` level 2 and keeping nothing.
- **Shared memory**:
  - getting a block twice counting once;
  - `ERROR_INVALID_ADDRESS` for a non-block.
- **Semaphores**:
  - 136 processes holding one shared semaphore open (the Control Program Guide gives no such limit; its 64K shared, 64K private per process and 65535 opens are followed);
  - the owner-died hand-over when a single thread ends;
  - a post of a `DCE_POSTONE` / `DCE_AUTORESET` event that nobody waits for stays until the next wait;
  - `ERROR_SEM_OWNER_DIED` told by the request, the wait and the queries, not by an open or a new list with such a mutex;
  - closing an owned mutex without waiters;
  - `ERROR_TIMEOUT` when the process ends;
  - pid / tid 0 for an unowned mutex;
  - `ERROR_INVALID_PARAMETER` for NULL outputs;
  - 0 written by a redundant `DosResetEventSem`;
  - names case-insensitive and unique across kinds;
  - `ERROR_SEM_NOT_FOUND` for the wrong kind;
  - `ERROR_INVALID_HANDLE` for deleting a non-member;
  - `ERROR_TOO_MANY_SEMAPHORES` before a duplicate;
  - muxwait flags with neither or both `DCMW_*`;
  - a closed member giving `ERROR_INVALID_HANDLE`;
  - wait-all returning the last record's user value;
  - a shared muxwait list (ADR-0050): private members `ERROR_WRONG_TYPE`; members waited on by a process that never opened them; `DC_SEM_SHARED` in `DosQueryMuxWaitSem` for every shared list.
- **The Landlock sandbox** (ADR-0111): the display and sound paths (tested on Wayland with PipeWire and NVIDIA, else with SDL's dummy drivers); the list of devices, NVIDIA's first 32 cards by name; the resolver's sockets (`/run/systemd/resolve`, `/run/nscd`, `/run/avahi-daemon`); the library directories executable; the program's directory readable.
- **Shared memory access** (ADR-0049):
  `ERROR_INVALID_PARAMETER` from `DosRead` / `DosWrite` for a buffer in a block not held; a get or give without `PAG_WRITE` is read-only to that process; asking again keeps the larger access; `DosQueryMem` reports an arena page the process does not hold as `PAG_FREE`.
  A process holds a block once, however often it got or was given it: the sources disagree: the Control Program Reference's `DosFreeMem` and `DosGetSharedMem` speak of a count of references,
  while the PM Guide's chapter on dynamic data exchange has the sender give a block, `WinDdePostMsg` give it again and the receiver free it once. A count would leak each such message's block.
- **No address randomisation in the guest** (ADR-0125): whether OS/2 itself randomised anything is not known.
- **The host and network databases, the resolver** (TCP32DLL 13–54):
  the host's `/etc/hosts`, `/etc/networks` and `/etc/services` when `%ETC%` has no `HOSTS`, `NETWORKS` or `SERVICES`, and `/etc/resolv.conf` when `%ETC%\RESOLV2` names no server (`RESOLV2` read in `resolv.conf`'s format;
  with a server there `gethostbyname` asks it before `HOSTS`, as the reference says, and `gethostbyaddr` follows that order too, without one `HOSTS` comes before the host's resolver);
  `%ETC%\PROTOCOL` keeping one alias per protocol and names of at most 20 bytes; `%ETC%\HOSTS` asked before the host's resolver, and a `SERVICES` file there the only services database; hostents without aliases;
  `res_send`'s two rounds of five seconds;
  a reply taken only when it repeats the query's questions (names case ignored), BIND's `res_queriesmatch` rule, a query without questions or one Warpine cannot read asking nothing, an error reply without questions or answers taken;
  the `h_errno` each failure sets; no `_res`, so `res_mkquery` always adds the default domain to a single label (`RES_DEFNAMES`); an `IQUERY`'s record with the root as its name and TTL 0;
  `dn_find`'s `dnptrs` the first name's slot, as the reference says, but `dn_comp`'s the message's.
- **SOM dynamic dispatch** (ADR-0126):
  the apply-stub protocol and `somApplyInfo`; `TCKind`'s values (from C's numbering of the Reference's list); `tk_char` widened as signed; `somVaBuf_add`'s 1 / 0; telling Open Watcom's `va_list` from GCC's by what it leads to.
- **The keyboard's default echo** (on): the KBD reference names ASCII as the default input mode only; `KbdCharIn` taken not to depend on the mode.
- **The extended LIBPATHs** (`DosSetExtLIBPATH`): `%EndLIBPATH%` allowed in a BEGIN value and the reverse; `ERROR_INVALID_PARAMETER` for a value over 1024 bytes, `ERROR_NOT_ENOUGH_MEMORY` when the expansion makes it longer.
- **`PrfQueryProfile` / `PrfReset`**:
  lengths counting the NUL; `PMERR_BUFFER_TOO_SMALL` for a short buffer; `PMERR_INVALID_PARM` when `pszSysName` is not the system profile; `PL_ALTERED` posted with 0, 0 to every queue of the session; the user profile changed for the whole session (kept in its directory).
- **`WinSetCp(0)`** refused as an unknown codepage (`PMERR_RESOURCE_NOT_FOUND`): the PM Reference lists the codepages a queue takes and gives 0 no meaning.
- **The ANSI cursor position report** (`ESC[6n`): `ESC[row;colR` without zero padding and without a CR after it; served to `DosRead` of the console but not of redirected standard input; at most 256 bytes waiting.
- **The system-call filter** (ADR-0124):
  the deny list (checked on SDL's dummy drivers only); `clone3` answering `ENOSYS` relying on the C library's fallback to `clone`; the desktop server refusing `execve`; `personality`, `kcmp` and the NUMA calls left allowed.
- **Fuzzing** (ADR-0112): a minute per target in CI; the protocol target's shims for four constants and a helper.
- **No-execute memory** (ADR-0131): `XCPT_EXECUTE_ACCESS` in `ExceptionInfo[0]` for an instruction fetch from a no-execute page; stacks, data objects and memory allocated without `PAG_EXECUTE` not executable (OS/2 on 32-bit x86 ran them).
- **Guests at ring 3** (ADR-0113):
  Warpine refusing, rather than performing, an API call's write through a guest pointer into the GDT, IDT, stubs or paging arena; one page per thread for the TSS and its ring-0 stack, at a ring-0 window after the FS window;
  the program-visible selectors kept, ring 0 getting new descriptors at the end of the GDT; a thread that cannot get its page tables not starting (no unpaged fallback); an exception's frame moved below the guest's ESP;
  the list of privileged instructions and the EFLAGS a context record may set (masked at both rings); `TC_EXCEPTION` for an unhandled privileged instruction; a paging arena of 191 blocks capping a process's 32-bit threads;
  the whole system area below the TIB and the whole 4 MB of the thunks protected.
- **Page states** (ADR-0114):
  free memory not present, but another thread may reach memory just freed through its TLB (only the freeing thread's is flushed); `DosQueryMem` on untracked memory answering from the page tables;
  `ERROR_ACCESS_DENIED` for committing committed pages, decommitting reserved ones or changing uncommitted ones; `PAG_GUARD` without `PAG_COMMIT` refused, and accepted by `DosSetMem` although `fSET` lacks it;
  an unhandled guard violation going on; `DosQueryMem` on an uncommitted page reporting the allocation's access; the TLB flushed by toggling CR3's write-through bit (KVM's reload observed, not documented);
  a page an object without the write flag shares with a writable one stays writable;
  a sparse stack growing wherever it is touched and without calling handlers, `XCPT_UNABLE_TO_GROW_STACK` once from its bottom two pages, stacks of fewer than four pages committed whole, the main thread's stack taken as the header's `STACKSIZE` below the entry ESP (committed whole without one), `PAG_EXECUTE` reported for executable objects only, sparse stacks only at ring 3.
- **The session's cgroup** (ADR-0116): 8 GB and 8192 tasks by default; waiting up to 500 ms for the move.
- **Threads per process** (ADR-0115 and its 2026-12-08 addendum):
  at most 4096 a process (thread 1 and `THREADS=`'s 4095), from Warpine's paging blocks and PDPT pages, not from OS/2 (fewer where the host's KVM allows fewer vCPUs a VM); the 68 MB they take come off the allocator, which keeps 120 MB; `ERROR_MAX_THRDS_REACHED` (164) when it is full, as at the session's `THREADS=` limit.
- **A program's own breakpoint** (`INT3`, `INT 3`):
  `XCPT_BREAKPOINT`, continuable, with the context's EIP and `ExceptionAddress` both just past the instruction (the processor's trap frame), so a handler that continues goes on after it; unhandled, `TC_EXCEPTION`.
  16-bit code still ends as an unexpected breakpoint.
- **Exceptions and traps** (ADR-0110):
  - `DosUnwindException`:
    a record leaves the chain after its handler returns; handlers' results are ignored and nested unwinds not marked; `EH_EXIT_UNWIND` is never set; a report at a place without memory `ERROR_INVALID_PARAMETER`; the report and context records are allocated per call;
  - `DosRaiseException` sets `ExceptionAddress` to its return address;
  - the low 64 KB are not present for 32-bit threads, and a page fault's `ExceptionInfo` is the access type and the address;
  - FS shows the TIB through a window page after the system area, with a 4 KB limit; an unpaged thread keeps a direct FS base;
  - calls into the program left by `longjmp` end at the next call from above them on the same stack, or at the return of the call they were made in (also one that runs on a stack inside a caller's frame);
  - an exception's records have the last 64 KB of the program's memory in reserve (OS/2 builds them on the stack);
  - the SDK's unwinder treats hardware codes and `XCPT_SIGNAL` as signal frames, and lets an exception pass a trapping instruction outside every call site.
- **Signals**:
  - the must-complete limit of 65535;
  - only thread 1's sections holding signals;
  - an interrupted `MCI_WAIT` playing on;
  - CMD.EXE ending its child when interrupted;
  - a PM program's handlers getting INTR / BREAK without the focus it cannot take (`ERROR_INVALID_PROCID`).
- **Threads**:
  - a thread's windows destroyed without `WM_DESTROY`;
  - thread 1 ending alone while others run;
  - the exit code when thread 1 returns;
  - `DosWaitThread(0)` with nothing left to wait for → `ERROR_INVALID_THREADID`;
  - an ended thread reported once;
  - `DosKillThread` on itself;
  - its queue destroyed with it;
  - thread ids not reused.
- **Critical sections, timers, modules**:
  - a thread ending inside a section ends the section;
  - held threads ending with the process;
  - `ERROR_INVALID_THREADID` never returned;
  - the 32 ms tick, an interval of 0 as one tick, 64 timers;
  - a one-shot handle invalid after posting;
  - a closed semaphore stopping its timer;
  - "shared" meaning `DC_SEM_SHARED` or named;
  - `DosSearchPath` skipping unresolved elements, matching files only and keeping the caller's spelling;
  - `DosQueryModuleName` for handle 0 and for built-in modules (`C:\OS2\DLL\NAME.DLL`).
- **Suballocation**:
  - the error codes;
  - first fit;
  - the 1024-pool and 65536-range limits;
  - `DOSSUB_SPARSE_OBJ` / `DOSSUB_SERIALIZE` changing nothing;
  - shared pools (ADR-0133):
    every pool in shared memory being the session's, attaches counted per process (unsetting without one `ERROR_DOSSUB_CORRUPTED`), `ERROR_INVALID_PARAMETER` for a pool outside a block the caller holds, the 256-pool / 1024-range / 256-process limits.
- **Profiles**:
  - the program-list stubs (an empty list; every call 0 with `PMERR_INVALID_PROGRAM_HANDLE`);
  - a truncated `PrfQueryProfileData` returning TRUE, and a truncated string forced to end in NUL;
  - list sizes and counts;
  - `HINI_PROFILE` merging;
  - deleting what does not exist succeeding;
  - the last key removing its application;
  - NULL applications on write;
  - `PrfQueryProfileInt` overflow wrapping;
  - the 64 KB limit;
  - `PrfOpenProfile` creating files and reusing handles;
  - `PrfCloseProfile` of the system profiles failing;
  - the help calls' error codes and the `WinQueryHelpInstance` owner walk.
- **Request limits**:
  the owner's limit of 65535 requests (`ERROR_TOO_MANY_SEM_REQUESTS`) is also what `DosWaitMuxWaitSem` returns when a mutex it would take is at the limit, waiting for all then takes none, and waiting for any fails on the first ready mutex rather than trying the next.
- **Smooth frames** (ADR-0052):
  a frame being painted or resized waits at most 50 ms for its repaint before it is shown (once per paint); frame periods are bounded to 30–240 Hz; a session's period is that of the display the desktop server starts on.
- **GPU composition in the desktop server** (ADR-0161, 2026-12-04, not yet implemented):
  the textures' memory budget, `max(4 × the desktop's area, 256 MB)`, with the least recently drawn textures dropped first; a picture a client writes during an upload is taken to show half-written for at most one frame.
- **Input sent ahead** (ADR-0160, 2026-12-04):
  buttons, keys, typed text and drops are the events that can move where later input goes (pointer moves and wheel turns are taken not to); a program may have at most 64 input events unread before more for it wait.
- **Queues between processes, limits** (ADR-0172):
  at most 64 named queues a process and 1024 in the session, `ERROR_QUE_NO_MEMORY` from `DosCreateQueue` past either; an owner serves 64 connections, 8 from one writer process, and closes one idle for 30 s;
  a request is sent again only on a connection the owner closed before reading it, a late answer is `ERROR_QUE_INVALID_HANDLE`, and a wait stopped by a thread kill or the process's end `ERROR_INTERRUPT`;
  a package's process opening another program's queue gets `ERROR_QUE_NAME_NOT_EXIST`;
  one package's processes together record at most 128 names (`MAX_QUEUES_PER_PACKAGE`), and an owner outside packages refuses (`ERROR_ACCESS_DENIED`) a writer in another mount namespace;
  a table larger than its bound (1024 lines of the longest form) is an error that refuses new names, not an empty table.
- **The signal focus's screen group** (ADR-0093):
  the host process group and the package (`-` outside packages); detached processes (`EXEC_BACKGROUND`, and what they start) belong to none and never take the focus.
  The screen group is taken once per process; a job in the background of its terminal keeps it, and takes a `SIGINT` / `SIGQUIT` that reaches it there itself, since the terminal did not send it.
- **`DosWaitChild`** (ADR-0090):
  `DCWA_PROCESSTREE` waits for the named child and the `DosExecPgm` descendants each ended member recorded at its end (ADR-0090, not after a `SIGKILL`, for `pid` 0 as `DCWA_PROCESS`); `WinStartApp`'s children in a process group, so a screen group, of their own (ADR-0093); an action or an option other than 0 / 1 is `ERROR_INVALID_DATA` (13).
  The Toolkit 4.5 CP Reference lists both 13 and 87 without saying which applies; the 1.x reference lists only 13 for DosCwait (https://komh.github.io/os2books/prcp/021_L2_DosCwait.html).
- **`DosExecPgm` of CMD.EXE** (ADR-0014): CMD.EXE / OS2SHELL.EXE runs in the caller's process when synchronous (it reads that process's keyboard), and as a `warpine CMD.EXE` child process when asynchronous.
- **Imports of built-in modules**:
  an ordinal 0, or one past the module's 1024 thunks (SOM 4096; DOSCALLS and PMWP 1023, their traps), fails the load; a 16-bit import past its module's thunks (QUECALLS 64, PMSHAPI / OS2SM 128, the others 1024) goes to the unknown-call trap.
- **Warpine's own memory to `DosQueryMem`**: the supervisor-only areas (process tables, paging blocks, PDPTs, GDT / IDT) answer flags 0 (reserved, not committed, no access), not `PAG_FREE`.
- **KVM and TLB shootdowns** (ADR-0114):
  Warpine refuses to start without `KVM_CAP_IMMEDIATE_EXIT` (Linux 4.11) rather than run with kicks that may be missed; a shootdown that times out (2 s) fails the shared-memory call that would have let blocks go, which stay the process's, their pages mapped again, until a later call or its end.
- **Drive helper files** (ADR-0009):
  the EA sidecar capped at 64 KB, after OS/2's 64 KB of EAs a file, a change past it `ERROR_DISK_FULL` (as an EA too large for the host; OS/2's own error not verified);
  `.vol_label` read and written up to 255 bytes (a label is 11 characters, the rest room);
  no attribute or EA sidecar for a drive's root (its sidecar folder would lie outside the drive), so hidden or system on the root is `ERROR_ACCESS_DENIED` without extended attributes.
- **EAs past the host's xattr limit** (ADR-0009):
  on a drive keeping EAs as xattrs, one the host refuses as too large (`E2BIG` / `ENOSPC`:
  ext4 keeps one block, about 4 KB) goes to the EA sidecar instead, and the xattr of that name is removed; reads and listings look in both, a later small value moves it back.
  Warpine's own fallback: OS/2 has no such limit below its 64 KB a file.
- **Without 16-bit programs** (ADR-0220):
  `ERROR_BAD_EXE_FORMAT` from `DosExecPgm` of an NE program and `DosLoadModule` of an NE DLL, `PMERR_INVALID_APPL` from `WinStartApp`;
  a 32-bit program that calls a 16-bit entry point Warpine does not provide ended with a report naming it (exit list with `TC_EXCEPTION`, exit code 1);
  `VioRegister`, `VioGlobalReg`, `KbdRegister` and `MouRegister` always refused as already registered, and the `DeRegister` calls as with nothing registered; a handler `DosSetSigHandler` sets kept but never called, and a process flag ignored;
  a signal exception taken in a Far16 thunk's 16-bit code, its handlers run flat.
- **Modules that import each other** (ADR-0253, Warpine's own):
  the one a load reaches first initialized last; one that fails taking every module of its circle with it; a circle unloaded when nothing outside it uses it; terminations in the reverse order of initialization, for every free.
- **Loading modules from several threads** (ADR-0219, Warpine's own):
  a load waiting for another thread's initialization of the module or an import, and failing with it; the last of a circle of threads going on without waiting; a module's uses counted by loads and importers, its imports terminated after it and unloaded with it; the first failing `_DLL_InitTerm` ending the calls; a SOM class file with neither entry point given back before its code runs.

## Console

- **VIO text calls** (`vio_text.rs`, 2026-11-24):
  the pop-up being the saved and restored screen, the screen lock only keeping other threads out (status 1 / `ERROR_VIO_LOCK`) and outliving its thread, `VioGetState`'s answers (the EGA / VGA default palette, a black overscan, intensity 1 for bright backgrounds) and refusals, `VioGetCp` reporting the process codepage.
- **Logical video buffer** (ADR-0135, 2026-12-01):
  the buffer following other VIO output by copying the cells the screen changed after each VIO call and before `VioShowBuf` (output by `DosWrite` at the next VIO call); `ERROR_VIO_INVALID_PARMS` for `VioShowBuf` past the buffer, a length cut at its end, an odd offset starting at its cell; `VioGetPhysBuf` refused with `ERROR_VIO_EXTENDED_SG`.
- **Full-screen protocol** (ADR-0135):
  `VioSavRedrawWait` / `VioModeWait` never notified (no session switch, no mode lost to a pop-up); `ERROR_VIO_FUNCTION_OWNED` for a wait while another thread owns the function; `ERROR_VIO_RETURN` from an undone wait; an undo by any thread, also of an owner not waiting.
- **KBD calls** (2026-11-24):
  `KbdSetStatus` kept but not acted on, `KbdGetHWID`'s 0xAB41, `KbdSetHWID` taking the same `KBDHWID` (the reference gives its syntax only),
  `KbdSetCustXt`'s table recorded but not read (its format is in the Set Code Page IOCTL's reference) and a null table refused with `ERROR_KBD_PARAMETER`, `KbdSetFgnd` doing nothing, the keyboard layouts (ADR-0139:
  Warpine's own tables of US, UK, GR, FR, SP, IT, SV and SG, and of SU (Sweden's table), DK, NO, NL, BE, PO, SF, LA and BR (today's Windows layouts as Wikipedia describes them, which OS/2's may not match:
  the ABNT2 key at scan code 0x73, none of them taking a subcountry); dead keys:
  each layout's dead accents (GR `^ ´ \``, FR `^ ¨`, SP `\` ^ ´ ¨`, SV, SG and round eight's nine all five), the Latin-2 layouts (round nine C2:
  CZ, SK, HU, HR, SL with Croatia's keys, PL 214 / 457 and RO, Warpine's own tables of today's layouts as Wikipedia describes them,
  their AltGr digit row of `~ ˇ ^ ˘ ° ˛ \` ˙ ´ ˝ ¨ ¸` all dead but PL 457's, the ring as `°`, Romania's older QWERTZ keyboard with the cedilla letters `ş ţ` that code page 852 has, keys without a character in 852 left out, Shift with AltGr giving an AltGr letter's capital), the `fsShift` state's values (6–12 for caron, ogonek, breve, double acute, dot above, cedilla and ring), Latin-1's and Latin Extended-A's accented letters (acute also on `c n s z l r`), the accent-then-key case taking one more call, a dead key's `fbStatus` 0; Caps Lock on keys whose shifted character is the capital; only the default subcountries; `KEYB` a CMD built-in reaching CMD and its later children, its messages; an unknown `DEVINFO` layout giving US; typed keys following the host's layout, not the OS/2 one), `KbdSetCp` accepting the codepages Warpine knows, logical handles from 1, `KbdSynch` doing nothing, `KbdPeek` on streams keeping one key read ahead; the host's lock keys overriding `KbdSetStatus`'s lock bits at the next key in an SDL or VIO window.
- **Text console, its handles and states** (ADR-0251):
  - each error marked `own` in `targets/call_errors.toml`; `ERROR_VIO_DETACHED` from `VioPopUp` in a detached program, where a presentation space still works;
  - the order of the checks: the handle, a program without a screen, an open pop-up;
  - a mode's fields past the vertical resolution and a configuration's buffer sizes 0; a mode request without columns or rows keeping the screen's, its resolution a hint for the cells' height only;
  - the keyboard's bond (`KbdGetFocus`) held by the process and ended with its thread or handle; any thread freeing it; a second `KbdGetFocus` of the thread that has it, and its reads of handle 0, refused instead of waiting for themselves;
  - `KBDKEYINFO.time` on streams being the time of the read.
- **VIO window**:
  - `SSF_TYPE_DEFAULT` and unknown application types running windowed;
  - the largest size, the maximized place, the minimum size;
  - the view following the cursor;
  - the scroll-bar and menu look;
  - Alt+Space / Shift+Esc, and Alt+F4 ending the program;
  - mnemonics, and which items are enabled when;
  - keys in Mark mode: arrows, Page Up / Down, Home / End, Ctrl+Home / Ctrl+End moving a one-cell mark from the text cursor, Shift extending it, Enter copying it; autoscroll a cell every 60 ms past the view's edge;
  - Font Size as a pop-up list of sizes drawn from the 8 × 16 glyphs (OS/2 shows a dialog), the "any covered pel" resampling, the frame refitted to the whole screen, the size lasting only for the session;
  - Scroll as a mode ("Scrolling: " in the title) and its keys; other keys ignored in Mark and Scroll mode;
  - Hide leaving no window of the program active, the VIO frame's switch-list entry (a `FCF_TASKLIST` frame's fields), Ctrl+Esc opening the window list while the window is hidden; on the session's desktop with no frame active, Ctrl+Esc going to the session's Task Bar's client, else to the client active last, whose window list may show as the user's key went to it;
  - Help as a pop-up panel of keys (Warpine's own text);
  - Copy All's trailing blank lines;
  - Paste's scan codes and dropped control characters;
  - a program that asks for full screen given the window too (ADR-0221).
- **MOUCALLS**:
  - one handle, and `MouOpen` returning it again;
  - `MouOpen` failing without a display, and taking the driver's name `POINTER$` in any case of letters;
  - the 64-event queue dropping the oldest;
  - a move with a button change split into two events;
  - an all-zero record with no event and no wait;
  - mask filtering, mickeys, `MouSetPtrPos` queuing nothing;
  - the `NOPTRRECT` reading;
  - errors for short buffers and reserved bits;
  - text pointer limits, 3 buttons, 79 mickeys/cm;
  - the default masks;
  - the PM pointer in a window;
  - the hot key as button bits 1, 2, 4, none at first;
  - `MouGetThreshold` / `MouSetThreshold` taking the open handle as well as the reserved 0, `usLength` checked, Warpine's default levels, levels changing nothing;
  - `MouInitReal` always `ERROR_MOUSE_SMG_ONLY`.
- **ANSI** (sources: OS/2 FAQ 5.12, REXX Tips & Tricks, `VioWrtTTY`):
  - `ESC[J` / `ESC[1J` ignored;
  - unknown sequences swallowed;
  - a lone `ESC` shown;
  - `ESC[?7h` as `ESC[=7h`;
  - `SGR 2` as normal intensity;
  - underline ignored;
  - fills in the ANSI attribute, and scrolled-in lines in 0x07;
  - wrap off overwriting the last column;
  - TAB to the next multiple of 8;
  - `ERROR_VIO_INVALID_PARMS` from `VioSetAnsi`;
  - one state per process;
  - LF returning to column 0;
  - display modes 0–3 as 40 / 80 × 25 text (mono and colour alike), set and cleared; 4–6 ignored.
- **Console handles**:
  - `ERROR_INVALID_HANDLE` writing to a closed standard handle;
  - `DosSetFilePtr` on the console (OS/2 may say `ERROR_SEEK_ON_DEVICE`).
- **End of piped input**:
  - waiting `KbdCharIn` / `KbdStringIn` calls end the process with 0;
  - a partial line returned first;
  - `IO_NOWAIT` reporting no character.
- **REXX streams, PARSE, WPS handles, NLS, codepages**:
  names that failed to open are remembered for `STREAM` state, at most 64 (older ones forgotten together); a SEEK past 9223372036854775807 is Error 26; PARSE relative positions clamp to the string's ends at any magnitude;
  abstract handles are `0x00020001`–`0x0002FFFF` and file handles `0x00030001`–`0x0003FFFF`, wrapping within their range with up to 4096 probes; `cp_encode` substitutes one `?` per unmappable character for every codepage;
  `DosQueryCtryInfo` returns `ERROR_NLS_TABLE_TRUNCATED` for a buffer under 40 bytes, with `*pcbActual` the bytes written;
  the NLS calls take any country with any codepage, UTF-8 (1208) and 1004 among them.
- **Deep CMD.EXE and REXX input**:
  more than 64 IF / FOR commands nested in one line fail with "Too many IF and FOR commands inside one another."
  (Warpine's wording and limit); a REXX expression tree taller than 1000 (about 1000 terms of one operator) is error 11 (IBM's interpreter's limit is unknown).
- **VIO buffers**: `VioReadCellStr` goes on at the next line and stops at the end of the screen, as `VioWrtCellStr` does; `VioGetBuf`'s buffer holds at most 32,767 cells (65,534 bytes).
- **UCONV part-way conversions**:
  `UniUconvToUcs` returns `ULS_ILLEGALSEQUENCE` for a multi-byte sequence cut short at the end of the input, the pointers left at its start; no separate "more input needed" code is used.
  `UniStrToUcs` gives `ULS_INVALID` for such a one, as its page has both codes; what comes before it is converted, without a NUL.

## Other

- **Files of later versions** (ADR-0252, Warpine's own): one is refused and never written over; `PMERR_INI_FILE_CORRUPT` for a profile, `ERROR_MR_INV_MSGF_FORMAT` for a message file, `PMERR_INV_METAFILE` for a metafile.
- **A lock of the C library wanted in a critical section** (ADR-0248, Warpine's own): the section is left while it is waited for.
- **libc++'s configuration** (ADR-0103, Warpine's own):
  `__config_site` without threads, a monotonic clock, the file system, the random device, localization, wide characters, modules and time zones;
  `type_info` compared by name (`_LIBCPP_TYPEINFO_COMPARISON_IMPLEMENTATION` 2, as `sdk/libcxx/typeinfo.cc` does across modules); the hardening mode none, a check a program turns on trapping (`__assertion_handler`);
  the host compiler's `__linux__` / `__unix__` taken away for libc++; `fpos_t` a byte offset; `<uchar.h>` without its conversion functions.
- **C++ exceptions through calls into a program** (ADR-0207, Warpine's own):
  the unwinder's two calls (`WrpQueryCallbackCaller`, `WrpLeaveCallback`, WARPINE.42–43) taking the frame's CFA;
  which calls an exception may leave (window procedures, `WM_CREATE`, `WM_MINMAXFRAME`, chains that only return, a message another program sent during a wait for messages, a module's `_DLL_InitTerm` at its load,
  left as an initialization that failed, `*phmod` 0 and nothing freed (2026-12-18 addendum), and at its free, the module gone but its objects kept until the process ends and the rest of its termination skipped,
  and a window's destruction, the windows not yet sent `WM_DESTROY` removed without it and the hooks not yet called skipped);
  a message left so answered as failed; the API left returning nothing and no notification telling the window;
  WE programs making the same calls with 32-bit values, as their code and stacks lie below 4 GB, and a frame past 4 GB refused;
  a call's frame found by its procedure's CFA exactly, kept when the call is set up (2026-12-18 addendum); what Warpine finishes for a call with work left (2026-12-20 addendum):
  a modal loop ended as a dismissed dialog's and its dialog destroyed without `WM_DESTROY`, a dialog being made destroyed, an owner call finished as one answered FALSE, a message interest, a sort or a filter not applied, a tracking ended, the message an input hook threw on dropped, a `WM_HITTEST`'s pointer event dropped, a standard dialog's `lReturn` not written;
  and which stay refused (REXX handlers).
  Since round eighty-one:
  a drag left ended as a cancelled one, `DM_DRAGLEAVE` coming after the exception was caught, with no `DM_ENDCONVERSATION` or `DM_DROPHELP`; a window that throws at a drag's message taking no drop; a send left given up, its answer dropped.
- **Soundness rules** (ADR-0191, Warpine's own):
  a freed window handle given out again only after its slot's whole range;
  the `PMERR_*` picked where the PM Reference lists more than one for a call, or none (`PMERR_PARAMETER_OUT_OF_RANGE` for `WinDispatchMsg` / `WinQueryWindowPos` with a NULL pointer, `PMERR_INVALID_HWND` for `WinDestroyWindow` on another thread's window);
  `WM_QUIT` and `WM_INITDLG` queued past the 4096-message limit (`WM_INITDLG` only for notebook pages and standard dialogs since round eight R3); `wpFree` of a locked object freeing it after removing it from every list;
  `WinReplaceObjectClass` taking only the SDK's or registered classes, following at most four replacements, and refusing to undo a replacement by another class than the one named;
  the palette manager's bounds (4096 entries a palette, 256 palettes a process), an index past a selected palette's end drawing in the index's default colour, only `LCOLF_CONSECRGB` tables, `PC_EXPLICIT` ignored, `GpiAnimatePalette` counting every animating entry it changed, `GpiQueryPaletteInfo` with a count of 0 answering the size, `WinRealizePalette` answering 0;
  `WS_CLIPSIBLINGS` clipping to the window's own rectangle too, and windows without it (and with `WS_PARENTCLIP`) drawing unclipped; `HK_JOURNALRECORD` called for pointer, button and key messages only, before the input hooks;
  a shared container record vanishing with its owning container; in-use emphasis drawn as a diagonal hatch in `SYSCLR_BUTTONDARK` behind the record's picture;
  the work area taken from the lowest-numbered client's Task Bar, only maximizing following it (not minimized icons or default positions);
  the Trash Bin's folder name `Trash Bin` at each drive's root, its EA `WARPINE.TRASHORIGIN`, the `WrpWPS:Trash` records, a taken name numbered on restore, an object that cannot be stored deleted at once by Delete, no Shredder;
  the LaunchPad's look (no title bar, a thin border and a grip at its left end to drag it by, first placed centred near the bottom of the screen, Close on its button-2 menu), its 32 buttons, a running program matched by its switch-list title starting with the object's title, Shift starting another, its default buttons;
  Ctrl+Esc posting `WM_WRPWINDOWLIST` to the session's Task Bar (0x0FB6) and the bar activating itself for the menu's keys, the desktop's view leaving the bar's strip;
  Delete asking before deleting for good what cannot go to the Trash Bin, and doing nothing without a window to ask on;
  the Task Bar's layout, its 28-pel height at the top, its menu's contents, a click on the active program's button minimizing it, the clock read every 30 s;
  `WM_MOVE` posted, and a standard frame's move told to its client (`CS_MOVENOTIFY`), not a window's moves with its parent.
- **WE's container** (ADR-0179, Warpine's own):
  the stub's message and its exit code 1; the LX header's CPU and OS types 0 in a WE file; the CPU level 1 `lx-link` writes; the signature `WE`; the extension header's place, version and fields (CPU baseline, 64-bit image base and stack sizes, the unwind object); the 64-bit fixup source type's number; `.eh_frame` in an object of its own; images under 4 GB.
- **WE's execution and memory** (ADR-0180, Warpine's own):
  a WE thread's PDPT in the page of slot + 2048, so at most 2048 threads a WE process; CPUID reporting long mode to every process; RDI, RSI, RDX and RCX at entry (module handle, 0, environment, command line);
  `ERROR_INVALID_FUNCTION` for a call WE programs cannot make yet; the user and ring-0 code descriptors rewritten as 64-bit ones in a WE process; an exception no handler of the program's takes ending it as a trap, with its report;
  the same API thunks as 32-bit programs; pointer arguments told from the SDK headers (what one past 4 GB may be:
  ADR-0187, 0210, 0213); the 64-bit TIB and PIB layouts; handles of 32 significant bits; the fourth paging level built over the PAE tables.
- **TCP/IP with IPv6** (ADR-0181, Warpine's own; built; TCPIP64's import names `tcpip64_<name>`, its `int` results sign-extended, `close` and `gethostname` in `<unistd.h>`, `poll`'s `POLLNVAL` for a number that is no socket;
  `getaddrinfo` asking `%ETC%\HOSTS` before the host, at most 64 answers, `gai_strerror`'s texts;
  `SIOCGIFMTU` at Warpine's own number `_IOWR('i', 120, …)` (the only public source of OS/2's, LIBCn's `sys/sockio.h`, carries the BSD advertising clause, ADR-0175), the 64-bit `ifreq` / `ifconf` of WE programs, `SIOCGIFMETRIC` and `SIOCGIFDSTADDR` not offered, `SOCENXIO` for an unknown interface name):
  a `hostent` of at most 16 addresses and 8 aliases in 1 KB, the host's canonical name as `h_name` with the name asked for as an alias;
  a 32-bit program's sockaddr read as BSD 4.4 when its second byte is non-zero, and written back in the layout its first sockaddr had; `AF_INET6`, `sockaddr_in6`, `getaddrinfo` and the rest offered to 32-bit programs at own TCP32DLL ordinals;
  the `IPV6_*` option values; TCPIP64's ordinals and its errno scheme (`sock_errno` with `errno.h`'s names).
- **Rust WE sockets** (ADR-0181, Warpine's own):
  `warpine_os2::net`'s API (names after `std::net`, `NetError`, `ErrorKind`'s mapping of `errno.h` numbers, `lookup_host` asking TCP's addresses and giving at most 16, `TcpListener::bind` setting `SO_REUSEADDR` and a backlog of 128).
- **Socket numbers** (ADR-0183, Warpine's own):
  numbers from 1 (0 unused), the lowest free first and reused after `soclose`, below `MAXSOCKETS` with `SOCEMFILE` past it; `bsdselect`'s masks read in 32-bit little-endian words, `nfds` capped at `BSDMAXSOCKETS` with `SOCEINVAL`, a set bit of no socket `SOCENOTSOCK`.
- **`%ETC%` files** (ADR-0009, Warpine's own): one larger than 256 KB is not read at all, where its first 256 KB were.
- **UTF-8 process codepage** (ADR-0184, Warpine's own): codepage 1208 as a process codepage for opted-in programs (`WARPINE_CODEPAGE=1208`), invalid input bytes as U+FFFD.
- **WE's exception handlers** (ADR-0180, Warpine's own):
  the 64-bit registration, report and context layouts; records on the faulting stack below the red zone; the floating-point state kept across a handler rather than in the context; 8 nested calls at most; `EH_NONCONTINUABLE` reported, a continue honoured.
- **WE's CPU** (ADR-0180, Warpine's own):
  a WE vCPU's CPUID limited to the psABI levels' features plus AES, PCLMULQDQ, RDRAND, ERMS, ADX and SHA; a program above the host's level refused before it runs; execute protection always on for WE (`WARPINE_NX=off` ignored); a WE program's INT 3 a trap.
- **Services** (ADR-0186, Warpine's own):
  the `.SVC` format and its defaults (`start = "demand"`, `restart = "no"`, a limit of 4 starts a minute), `RUN-<n>` names and at most 32 `RUN=` lines, the manager unconfined and on drive C only,
  started by a session's first program from outside Warpine, `after` ordering starts only, a 1 s wait doubled after a run under a minute up to 60 s, `Stop` by SIGTERM, a manager's state lost when it ends (10 s after nothing runs),
  packages refused.
- **Asynchronous I/O** (ADR-0185, Warpine's own):
  the whole API (WARPINE.32, 35, 62 and 63, `WRPIOREQUEST`, `WRPIORESULT`); limits (depth 1024, 16 queues, 16 workers, 64 MB a request); a request not well formed stopping the submission; completions in finishing order; a cancelled request's completion dropped; a write to a pipe or socket stopped partway by a cancel reporting what it wrote.
- **A child's keys** (ADR-0014, Warpine's own):
  the 8-byte key record (`chChar`, `chScan`, `fbStatus`, 0, `fsState`, two zero bytes) and `WARPINE_KBD_RELAY=0`, or the descriptor beside a standard input of data (round eight C3:
  3–1023, made close-on-exec in the child, so its own children do not share it; a window's program whose host standard input is a regular file or a pipe reads it as data on handle 0, one on a terminal or `/dev/null` the window's keys);
  only a child waited for (`EXEC_SYNC`, CMD.EXE's foreground program) gets the window's keys; keys typed after the child ended its input but before it exited are lost; `EXEC_SYNC` CMD.EXE a child process rather than in the caller's.
- **PM in UTF-8** (ADR-0184 step 5, Warpine's own):
  1208 in `WinQueryCpList` for an opted-in program only; a typed character of several UTF-8 bytes as one `WM_CHAR` a byte; the built-in controls dropping a character left unfinished by another message.
  GPI's per-byte calls (`CHS_VECTOR` increments, `GpiQueryCharStringPos`, `GpiQueryWidthTable`) know DBCS pairs, not UTF-8 sequences.
- **The UTF-8 opt-in** (ADR-0184 step 4, Warpine's own):
  `lx-link --utf8`'s resource type `WRP_RT_FLAGS` (0x7FF0, far above OS/2's types; id 1, `WRPF` and a flag word), refused for a DLL; a package's `codepage = "utf-8"` in format 2 (no other value); either making 1208 the process codepage at start, over `WARPINE_CODEPAGE`.
- **Keys in UTF-8** (ADR-0184 step 3, Warpine's own):
  a character's UTF-8 bytes as successive key packets with scan code 0 after the first; `KbdStringIn` editing by character (Backspace rubbing out a wide character's two cells, a character that does not fit dropped whole); 0xE0 an extended key's prefix only with a nonzero scan code, in every codepage.
- **VIO in UTF-8** (ADR-0184 step 2, Warpine's own):
  one character a cell, a wide one (a coarse table of UAX #11's Wide / Fullwidth ranges, `vio_utf8.rs`) over two cells with U+FFFF, a Unicode noncharacter, marking the second (a written U+FFFF shows as U+FFFD);
  combining marks take a cell of their own; a wide character at a row's end leaves a blank and moves on; `VioWrtCellStr` gives a character its first byte's attribute; reads give UTF-8 and leave out a character that does not fit whole;
  `VioWrtNCell` / `VioWrtNChar` and the logical video buffer stay a byte a cell.
- **Package records** (ADR-0172, part 2, Warpine's own): `pkg-<host pid>` in the guarded directory, packages granted it read-only; a recorded writer served only by its own package's owner.
- **Queue names and places** (ADR-0172, Warpine's own): a holder outside packages taken before a package's for a writer outside packages, the writer's own package's first; 16 places per other mount namespace.
- **FIFOs on a drive** (ADR-0035, Warpine's own):
  a read open of a FIFO not waiting for a writer (a read then waits for one); a write-only open without a reader retried every 100 ms (`ERROR_PIPE_NOT_CONNECTED` inside, `ERROR_INTERRUPT` on a signal).
- **TCPIP64's lengths** (Warpine's own): a `size_t` argument above 4 GB saturates at 4 GB − 1 rather than failing with `EINVAL`.
- **TCPIP32** (ADR-0182, Warpine's own):
  a TCPIP32 call with a socket address setting the process's sockaddr layout to BSD 4.4, another shared call and `accept_and_recv` only when it has none yet;
  `tcp_h_errno1`'s place one for each thread, written by a failed look-up and read by `tcp_h_errno` and `herror`; `set_errno` taking `sock_errno`'s numbers or BSD's and 0 clearing; `inet_aton` with a NULL address only checking the string;
  the def names `tcpip32_<name>`.
  Step 3 (2026-12-16):
  `send_file`'s results 0 / 1 / -1 (the reference's list lost its numbers; AIX's), `file_bytes` -1 for "to the end", `MSG_CLOSE` as its close flag and the file's position kept;
  `accept_and_recv` refusing a `*sock_accex` other than -1 with `SOCEOPNOTSUPP`; `os2_ioctl`'s interface index the host's;
  its `ifmib` count the entries given, `iftType` 24 for a loopback and 6 for every other interface, `iftOperStatus` up only when up and running, `iftMtu` held to 32767, `iftSpeed` the host's in bit/s held to 32 bits, `iftLastChange` and `iftInUnknownProtos` 0, the counters wrapped to 32 bits, `SIOSTATIF` and `SIOSTATIF42` alike;
  the ARP table's end an entry of zeros, its `at_hold`, `at_rcf`, `at_rseg` and `at_millisec` 0; the routing table's host routes first, `rt_ifp` and `rt_hash` 0, `metric1` the host's metric and the others 0;
  BIND's conversions setting `sock_errno` (`ENOENT` as 2) where they set `errno`; `inet_net_*`' IPv6 forms OpenBSD's (BIND 8's); `gethostbyname2(AF_INET6)` without `%ETC%\HOSTS`; `psock_errno` / `herror` as `perror`'s line, ending CR LF;
  hardware addresses shown as zeros (not left out) to a package with `network = "none"`.
- **WE DLLs** (ADR-0198, Warpine's own):
  a WE DLL's `_DLL_InitTerm` called System V with the module handle in RDI and the flag in RSI; a WE DLL without a stack (its extension's reserve and commit 0) and with its unwind tables in its data object;
  `ERROR_BAD_EXE_FORMAT` for a DLL of the other width (a WE DLL in a 32-bit process, an LX DLL in a WE one), and `lx-link` refusing to link a module with a DLL of the other width;
  the program's start through `WrpStartProcess` with its entry registers put back; no termination call at the process's end, as for 32-bit DLLs.
- **WE exit lists** (ADR-0180, Warpine's own): a routine called with RSP 8 below a 16-byte boundary under the initial stack and the termination code in RDI; no exit list after a fault yet.
- **WE threads** (ADR-0180, Warpine's own): a thread function's parameter in RDI, whole (`PFNTHREAD`'s `ULONG_PTR`, ADR-0214); RSP 8 below a 16-byte boundary at entry, the exit trap its return address.
- **WE's setjmp and message tables** (ADR-0180, Warpine's own):
  `jmp_buf` for WE (RBX, RBP, R12–R15, RSP, the return address); the string tables of `DosInsertMessage` and `DosGetMessage` in entries of 8 bytes, read where the program has them (ADR-0213).
- **LX and WE side by side** (ADR-0180, Warpine's own):
  `WRP_FAPPTYP_WE` (0x00010000) in `DosQueryAppType`'s flags for a WE file; a WE program's page faults (stale TLB entries, guard pages, memory allocated meanwhile) settled and resumed as a handlerless 32-bit program's are.
- **WE's pointers out and its C runtime** (ADR-0180, Warpine's own):
  a pointer to a data pointer taken as an output whose 8-byte place's upper half is cleared before the call, for the calls of `POINTER_OUT_CALLS` only (other pointers to pointers, tables the calls read, NULL only); the runtime's i386-only source (`divdi3.c`) left out of its WE build.
- **Containers in WE programs** (ADR-0188): a `CFA_STRING` value taking a pointer's 8 bytes of the record, the other field kinds 4.
- **WE's TIB and PIB** (ADR-0180, Warpine's own):
  64-bit copies 0x80 past the thread's 32-bit TIB and 0x40 past the 32-bit PIB, written at thread 1's start and at each `DosGetInfoBlocks`; `tib_pexchain` NULL at a thread's start, then the head of its chain of 64-bit registration records, which may lie in any memory of the program's and which `DosGetInfoBlocks` leaves alone (ADR-0213).
- **The calls WE programs may make** (ADR-0180, Warpine's own):
  the parameter classes `gen_api gen-we-calls` derives from the headers (a value, a pointer to data laid out alike, a NULL-only pointer to data laid out otherwise); the calls left out (function pointers, 64-bit or structure values, `...`, the sub-dispatched modules, handlers reading the vCPU).
- **Asynchronous I/O's budget** (ADR-0185, Warpine's own): 128 MB of held write data a process; `ERROR_NOT_ENOUGH_MEMORY` past it; `ERROR_INVALID_HANDLE` for a wait whose queue was closed.
- **Packages' services** (ADR-0186, Warpine's own): manifest format 3's `[service-NAME]` tables (at most 8), the names `<ID>:<NAME>`, a package's session service starting with the session.
- **WE's structure layouts** (ADR-0180, part 11, Warpine's own):
  `EAOP2`, `PRFPROFILE` (packed), `LISTIO` / `LISTIOL` (packed) as the SDK headers lay them out for x86-64 (`FILELOCKL` alike at both widths); conversion into 32-bit copies, what the call wrote copied back but the pointers.
- **PM for WE, stage 1** (ADR-0188, Warpine's own):
  window procedures narrowed to 32 bits (refused past them), System V frames for Warpine's calls into a WE program below its red zone.
  A value a call only writes (`WinGetMsg`'s `MPARAM`s, `WinQueryClassInfo`'s window procedure) is not checked on the way in (ADR-0188).
  Message parameters of 64 bits:
  whole within the program, a value past 32 bits to a built-in window taken as a pointer above 4 GB, or whole where the window keeps it for the program (ADR-0214), refused otherwise; results whole.
- **WE's `VIOMODEINFO` / `VIOPHYSBUF`** (ADR-0180, part 17, Warpine's own): their 64-bit layouts, `cb` narrowed to the 32-bit end of what it covers.
- **The profile's lock** (ADR-0130, Warpine's own):
  an open-file-description lock on `C:\OS2\LOCKS\<hash>.LCK`, a 5 s wait before writing without it; `WrpWpsReserveHandle` (WARPINE.36) writing a class-only record with the handle.
- **SOM for WE** (ADR-0189, Warpine's own: no public 64-bit SOM):
  every SOM structure in words of a pointer's width (pointers, `long`, `unsigned long`, as the SDK's headers compile under LP64), instance data aligned to 8;
  a word past 32 bits taken as a pointer into the window, one into the reservation area (its stand-in, ADR-0213) or a signed value;
  a size past 32 bits one no heap has (`SOMERROR_OutOfMemory`), a module handle past them one the kernel never gave, an index, offset, token or version past them none there is;
  a WE apply stub reading the caller's System V `va_list`; `somVaBuf`'s `va_list` with every argument in its overflow area; `WrpSomVLPrintf` (SOM.3122); TypeCodes sized as LP64's C types; the bus's `long` values held to CDR's 32 bits.
- **WE's high memory** (ADR-0187, Warpine's own): a 2 GB pool at guest-physical 1 GB mapped at 4 GB (2.75 GB, to 3.75 GB, the top 256 MB below 4 GB left free:
  ADR-0203 addendum 2026-12-18, the larger pool; then 3 GB of frames at guest-physical 4 GB under a 64 GB reservation area at 512 GB (ADR-0210 stage 5:
  the area's place and size, one PDPT shared through PML4 entry 1, page states as runs, its tables on small pages), asked for with `WRP_OBJ_AREA` (ADR-0213) or given for `OBJ_ANY` when the pool has no room, reached by every call (ADR-0213), `DosRead` / `DosWrite` in 1 MB chunks, a read past one chunk only for files;
  calls reaching only its committed pages, writable ones for writes; freed blocks' host pages given back before reuse; the allocator's best fit with merged free blocks; 2 MB pages where a run is whole:
  stage 4's design and its hardening; its tables in the slot past its memory, in use only while their 2 MB holds a page; reached only by its program's addresses, page by page through its entries; frames on first touch, a read of an untouched page as zeros, commits counted against the frames:
  ADR-0210), `OBJ_ANY` asking for it, the pool's own addresses refused; `--gdb` reading a reserved, uncommitted page of the window as zeros.
- **C++ for WE programs** (ADR-0109, Warpine's own):
  the unwinder reading a WE handler's report and context records at its CFA (where Warpine writes them) to step into the trapping context; WE keeping OS/2's handler chain beside `.eh_frame`.
- **`DosFindFirst` at `FIL_QUERYEASFROMLIST`** (ADR-0180, part 16):
  `FIL_QUERYEASFROMLISTL` (13) as the same with `FILESTATUS3L`; `ERROR_EAS_DIDNT_FIT` only for a first entry whose level-2 form fits, else `ERROR_BUFFER_OVERFLOW`; `oError` cleared when entries are written; a WE program's 24-byte `EAOP2` at the buffer's start.
- **WE's `PROGDETAILS` / `PROGTITLE`** (ADR-0180, part 15, Warpine's own):
  their 4-byte-packed 64-bit layouts, a structure's `Length` narrowed to the 32-bit end of the members it covers; the program list's queries writing them at the program's width with `Length` 96.
- **WE programs' stacks** (ADR-0180, part 14, Warpine's own): `lx-link --stack` / `--stack-commit` (bytes, hex, K / M; 8 KB to 16 MB), a WE program's `stack_commit` committed at its stack's top at the start.
- **WE programs' VIO window** (ADR-0180, part 12, Warpine's own): a WE text program gets a VIO window as a 32-bit one does, its console calls (`DosRead` / `DosWrite`) served there; on streams none.
- **WE floating-point exception handlers** (ADR-0180, part 10, Warpine's own): a continue after #MF / #XM keeps the handler's FCW, FSW and MXCSR over the state saved at the exception.
- **WE programs' signals and unhandled exceptions** (ADR-0180, part 9, Warpine's own):
  `XCPT_SIGNAL` to a WE program's handlers with the signal as its one 8-byte parameter; the exit list's termination code for an exception nobody took:
  `TC_EXCEPTION` for the CPU's and a raised one, `TC_KILLPROCESS` for a signal; WE's `jmp_buf` of 10 words, the chain head in the ninth.
- **WE's types and exceptions** (ADR-0109, Warpine's own):
  the `_PTR` types' names in an OS/2-style API; pointer-sized `MPARAM` / `MRESULT`; `.eh_frame` tables for C++, beside OS/2's chain of exception registration records (kept:
  ADR-0109's second addendum).
- **Warpine's own pipes closed to a package** (ADR-0165):
  every pipe named `\PIPE\WARPINE\…` refused with `ERROR_ACCESS_DENIED` to a package's process and the processes it starts, served or opened; its object calls carried out in its own process when the Shell's bus service does not answer (ADR-0170 step 3).
- **A package kept from `C:\WARPINE` and from Warpine's profiles** (ADR-0165):
  changes in `C:\WARPINE` refused but for its data folder; its own user profile `C:\WARPINE\DATA\<ID>\OS2.INI`; `C:\OS2`'s profiles read only to it and to what it starts; `PrfReset` refused with `PMERR_OPENING_INI_FILE`; `ERROR_FILENAME_EXCED_RANGE` from `WrpQueryPackage` for a program path `szProgram` cannot hold.
- **A package started by `WinStartApp`** (ADR-0165, 2026-12-06): its program's `argv[0]` is the `.WAP` path the caller named, not the program's path in the package.
- **Other packages' data hidden from a package** (ADR-0165): every path below `C:\WARPINE\DATA` but its own folder refused with `ERROR_ACCESS_DENIED` when resolved, to read, list or change.
- **A package's devices** (ADR-0165):
  without `sound`, a package and what it starts play nothing, as without audio (`DosBeep` and `WinAlarm` silent, `mciPlay` `MCIERR_CANNOT_LOAD_DRIVER`); `serial` and `printer` unlock nothing yet.
- **A package's icon file and signer** (ADR-0165):
  `WrpLoadPackageIcon` (WARPINE.13) and `WrpQueryPackageSigner` (WARPINE.14), Warpine's own calls, their errors; an icon file read up to 1 MB, its entry at the display's pointer size whatever `cx` asks; the Settings notebook's Package page (above File; ID, version, program, "Signed by:").
- **The bus's launcher** (ADR-0167 step 2, Warpine's own):
  `warpine --bus-launcher` on a socket pair with the broker (`WARPINE_BUS_LAUNCH_FD`), started with it by the same starter; held calls answered `DONE_STARTING` and kept for 15 s; `Welcome.activates`;
  a provider that ends asked for again while calls wait (`LAUNCH_ENDED`); a provider not started again while it runs, 4 starts in any 15 s; providers started as `warpine <program>` without a parent's variables;
  `WARPINE_BUS_LAUNCHER=off` for the caller-side fallback.
- **A package's process in its session** (ADR-0169, Warpine's own):
  the session's directory granted to packages; the user profile's table in a guarded sibling (`<directory>.guarded`); the process inside its namespaces taking over its anchor's OS/2 id, thread slot, shared arena, semaphores and exit report.
- **Namespaces for packages, step 2** (ADR-0169, Warpine's own):
  a namespace shown by a descriptor sent with `Hello` (and `RegisterNamespace`), not read from `/proc/<pid>`; a `Hello` without one, or from an unregistered namespace, dropped; 16 registrations per client; a registration ending with its anchor's link; programs in other mount namespaces outside Warpine refused.
- **Namespaces for packages, step 4** (ADR-0169, Warpine's own):
  the sockets mounted by grant (`pipewire-0`, `pulse/native`, `WAYLAND_DISPLAY` or `wayland-0`, `/tmp/.X11-unix/X<n>`), read only; `PULSE_SERVER` / `PIPEWIRE_REMOTE` elsewhere and the user's D-Bus left out; the network namespace's loopback left down; the seccomp socket filter kept beside it; a bus link passed to the inner process for every network grant.
- **Namespaces for packages, step 1** (ADR-0169, Warpine's own):
  on by default since `ci/check_desktop.sh`'s `pkg-*` checks passed on one desktop (Wayland, PipeWire, NVIDIA; X11, PulseAudio alone and other GPUs not yet checked), off with `WARPINE_NAMESPACES=off` or `WARPINE_SANDBOX=off`;
  `WARPINE_IN_NAMESPACE` in place of `--package-sandbox`; the Landlock policy's paths as the mounts, bound at the same paths, plus the session directory, the services directory read only and the package's empty mount folder;
  the host's `/dev`, `/proc` and `/sys` bound; the root built in a `tmpfs` on `/tmp`, the old root at `/.oldroot`, the root remounted read only; `nosuid` everywhere, `nodev` but on `/dev`; the private runtime directory's mode 0700;
  the exit code 128 and the signal's number for a signal; the one-line fallback warning.
- **Signals kept in a package** (ADR-0169, Warpine's own):
  Landlock's signal scope for a package's process only, so its children, unscoped, still signal it; `DosSendSignalException` from a package to a program outside it answers `ERROR_INVALID_PROCID`.
- **The bus's address and links** (ADR-0167 amendment, step 1, Warpine's own):
  an abstract address `warpine-bus-<32 hex digits>` from `/dev/urandom`, chosen by the starter and written in `bus.address`; protocol version 2; `NewLink` answered by `Done` with the link's other end; `WARPINE_BUS_FD` as `<fd>:<parent pid>`; every package joining the bus before its sandbox closes; no bus for packages on a kernel before Landlock ABI 6; the signal scope not set (decision 2 named it).
- **Where notifications show** (ADR-0171 step 3, Warpine's own):
  `WARPINE_NOTIFICATIONS=auto|host|desktop` and its default, `ERROR_GEN_FAILURE` for `host` when the host failed; the Shell's 5 in 10 s per sender (16 senders remembered, programs outside packages together), the summary `<ID>: title`, its window only on `ERROR_NOT_SUPPORTED`, 16 notifications waiting for the host.
- **A notification's actions** (ADR-0171, Warpine's own):
  `WrpNotifyHost` (WARPINE.64), its record, its action list's form (key and label pairs, double-NUL ended), at most 4 pairs of 64 bytes;
  `WM_WRPHOSTNOTE` = 0x0FB1, `mp2` = MPFROM2SHORT(kind, value), `WRPNOTE_ACTION` 1 with the action's number, `WRPNOTE_CLOSED` 2 with the reason (another reason reported as 4); 64 notifications watched, the oldest forgotten;
  the events heard on a second connection with a match rule naming the server's well-known name and each signal's sender checked against its unique name.
- **A notification's icon** (ADR-0171, Warpine's own):
  `WrpNotifyHost`'s icon:
  one made from an image only (not a system pointer), at most 128 pels a side; sent as `image-data` (the 1.2 name, not `image_data` / `icon_data`), RGBA with alpha, no icon name; the Shell's 32-pel package icon, only for a package installed in `C:\WARPINE\APPS`.
- **Notifications on the host's desktop** (ADR-0171 step 2, Warpine's own):
  `WrpNotifyHost`'s return codes (`ERROR_BUSY` over the limit, `ERROR_NOT_SUPPORTED` without a service or a PM desktop, `ERROR_ACCESS_DENIED` for a package), 255 characters a text, the session's 20 in 10 s,
  the desktop call `HostNotify` (protocol 16, 1024 bytes a text), the 16 s a program waits, a kept connection tried again once, a program without a desktop link refused unless `WARPINE_DESKTOP=local`.
- **The user's choice of program for a package's file** (ADR-0167, Warpine's own):
  `org.warpine.Shell.ChooseOpener`, TRUE when shown and the caller not told the choice, the window ("Open with (ID)", the first selected, Enter as Open), at most 4 at once, the checks made while the call is served and the chosen object found again by its ID.
- **Actions for packages' notifications** (ADR-0171, Warpine's own):
  `org.warpine.Notifications.NotifyEx` and its signals `ActionInvoked` / `Closed`, the bounds (4 pairs, 63 bytes, a key of letters, digits, `-`, `_`), 0 for a dropped one, the 16 watched, `Closed` with reason 1 on Warpine's desktop and 4 when shown nowhere;
  the directed signal (`EmitTo`, bus protocol 3) delivered only to a subscribed destination, nobody for a name nobody owns; `WrpBusEmitTo` as WARPINE.41.
- **The host's session bus** (ADR-0171 step 1, Warpine's own):
  the client's limits (4 MiB a message, nesting 64 deep, 5 s a reply), only Unix addresses, the first that connects; `warpine --host-notification`; a notification's app name `Warpine`, no icon, urgency normal, 8 s.
- **C++ bus bindings** (ADR-0166, Warpine's own): `somidl -s xbus`, `<stem>_bus.xh`, the skeleton calling member functions, `<Class>_BusProxy` and its members (calls only, the timeout defaulting to 0).
- **`WinFlashWindow`'s alarm** (Warpine's own): `WA_NOTE` (the Reference names no alarm), one sound a flash however many frames flash, a flash beginning as the title bar turns, none added by starting a frame that flashes already.
- **`WinEnableWindowUpdate`** (Warpine's own): `WS_VISIBLE` is left as it is and no `WM_SHOW` is sent (the Reference sets the bit and sends it); a destroyed window's image is removed as usual.
- **The MCI `capability` answers** (Warpine's own, for its waveaudio device):
  every TRUE / FALSE item, `preroll time` 0 and `preroll type` none, `message` TRUE only for the string commands Warpine carries out, a missing item `MCIERR_MISSING_PARAMETER`.
- **Activation after a destroyed frame** (Warpine's own):
  the next frame is found as for minimizing (visible, enabled, not minimized, topmost first); a destroyed window is told nothing.
- **Rounded boxes** (Warpine's own): rounding larger than the box cut to its sides (an ellipse at most); each corner of 2 to 32 straight segments; the rounded outline drawn through the general polygon path, also for an axis-aligned box.
- **Presentation-space defaults** (Warpine's own reading of the PM Reference):
  a current value "set to the default" is one equal to it, so it follows a new default; `GpiResetPS` with `GRES_ATTRS` restores them, and they are saved and restored with the rest of the state by `GpiSavePS` / `GpiRestorePS`; `GpiSetPS` keeps the current and default viewing limits.
- **Line ends and joins** (Warpine's own):
  a mitre longer than ten half-widths bevelled (the PM Reference names no limit); round ends and joins as polygons of 8 to 64 sides; a line one pel wide drawn as before, under a one-pel brush, whatever its end and join.
- **Volume labels** (Warpine's own):
  the characters a label may not hold (a FAT file name's), a package's process refused (`ERROR_ACCESS_DENIED`), `LABEL`'s prompt and messages, an empty answer leaving the label, the label kept in the drive root's `.vol_label` as before.
- **Recording** (`gui/audio_record.rs`, `loader/mci_record.rs`):
  `WARPINE_AUDIO_SOURCE` and what a recording from it is (the file in real time from the `MCI_RECORD`, converted to the device's format by the nearest sample, channels mixed or repeated, silence after its end);
  an empty device's format (44.1 kHz 16-bit stereo); inserting by default; a recording without `MCI_TO`, and a device's samples, ending at 64 MB; at most 8 recordings a process;
  `MCI_SAVE` without `MCI_SAVE_FILE` saving to the element, and a saved file becoming the element; `MCIERR_UNSUPPORTED_FUNCTION` with nothing to record from;
  the string commands `record DEV [from N] [to N] [insert|overwrite]` and `save DEV [FILE]`; `capability … can save` TRUE, `can record` TRUE only with a recording device or a source file;
  a device's recording pulled in as the program asks about it;
  a package's processes (and what they start) recording nothing, neither from the device nor from a source file, their `sound` grant being for playback (code review of round nine group C).
- **Captured sound** (`gui/audio_capture.rs`):
  `WARPINE_AUDIO_CAPTURE=DIR` plays every voice of a process (not a package's) in real time, at 10 ms ticks, into `DIR/<pid>-<voice>.wav` in the voice's own format, scaled by its levels and gain, in place of a device; a test aid of Warpine's, no OS/2 counterpart.
- **MCI channel levels** (Warpine's own):
  the louder channel's level as the voice's gain and the other channel scaled down to it as the backend feeds the sound, in chunks of 200 ms (`FEED_AHEAD`), so a channel's change while playing is heard within that, and a main loop held up longer than that leaves a gap in the sound (code review of round eight group C:
  kept, as a longer lookahead delays the change as long); an unknown `ulAudio` refused with `MCIERR_INVALID_FLAG`; `MCI_STATUS_VOLUME`'s two words (the item's value from Open Watcom's `mcios2.h`).
- **A choice of program for a package's file** (ADR-0167, Warpine's own):
  `QueryOpeners` / `OpenFileWith` on `org.warpine.Shell`; program objects named by their object IDs (only those with one), in the order the associations are found, at most 16; for a package the same checks as `OpenFile` and only programs in `C:\WARPINE\APPS`; for a program outside packages every associated program.
- **A name for a program inside a package** (ADR-0170, Warpine's own):
  the `.WAP`'s OS/2 path, then the program's path in the package (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`), split at the first folder ending in `.WAP`;
  read from the `.WAP` (at most 1 GB) by `DosExecPgm`, `WinStartApp` and `DosQueryAppType` only, not by `DosOpen` or folder listings;
  such a program starts in its package's data folder (a program the package itself started keeps its directories); the Shell's `EXENAME` for another of a package's programs an `.EXE` only, checked by `DosQueryAppType`;
  its program object shows the package's icon.
- **The Settings line naming a package** (ADR-0170 step 4, Warpine's own): "Made by package <ID>" on the General page, below Template, read from `WrpWPS:Owners` by the object's ID, control ID 102.
- **An uninstalled package's objects** (ADR-0170 step 4, Warpine's own):
  removed at the Shell's next start when no `.WAP` in `C:\WARPINE\APPS` has their owner's ID, a package run from elsewhere included; counted in the start line's "removed".
- **A package's `Win*Object` calls through the Shell** (ADR-0170 step 3, Warpine's own):
  `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject`, `WinOpenObject` and `WinQueryObject` of its objects over `org.warpine.Shell`;
  handles `0x0004xxxx` mapped to the Shell's object IDs in the package's own profile (`WrpWPS:ShellObjects`, `WrpWPS:ShellIDs`), an ID it gave as `<name>` found as `<PKG_<ID>_name>`; a refusal fails the call with no fallback;
  no Shell (no bus, none started in time):
  carried out in its own process as before; 5 s a call; a shadow's `TITLE` not changed by a package (it would rename the object); its shadow of a file opened only as `OpenFile` would (a program in `C:\WARPINE\APPS`, the grant asked again).
- **The Shell's object calls for packages** (ADR-0170 step 1, Warpine's own):
  `CreateObject` / `SetObjectData` / `DestroyObject` on `org.warpine.Shell` and their answers; owners in the user profile's `WrpWPS:Owners`; IDs `<PKG_<ID>_name>`, `<PKG_<ID>_OBJECT<n>>` when none is given;
  `WPShadow` only, of the package's own objects or files its grants or data folder hold; the keys allowed (`TITLE`, `OBJECTID`, `SHADOWID`, `DEFAULTVIEW`, eight `NO…` styles with `YES` only; step 2:
  `HELPPANEL` up to 65535, and for `WPProgram` `EXENAME` (the package's main program only, by name, written as its `.WAP` in `C:\WARPINE\APPS`;
  refused when it is not installed there), `PARAMETERS`, `MINIMIZED`, `MAXIMIZED`, `NOAUTOCLOSE`) and the whole call refused for any other; keys checked per class; `<WP_DESKTOP>` and `<WP_TOOLS>` only; 64 objects per package;
  programs outside packages unrestricted.
- **The services directory** (ADR-0167 amendment, Warpine's own):
  its name (the session directory's with `-services`), what lives there (the bus's socket and lock, the desktop server's socket and lock), a package's Landlock rules granting its session directory in place of `$XDG_RUNTIME_DIR`, a package joining the bus only when its manifest's `[bus]` names something, and the desktop server only for a PM program.
- **File I/O outside the drive manager's lock** (ADR-0168, Warpine's own):
  a handle number closed during its own I/O is not given again until the I/O ends; two threads on one handle share the host file's position; `HostDirBackend`'s lock-range check made just before each I/O, not under one lock with it; a copy or whole read checked under the lock and made after it, so a path changed meanwhile by another thread is copied or read as it then is.
- **The system message bus** (ADR-0166, all Warpine's own):
  the broker as a process per session ending 10 s after its last client; `bus.sock` / `bus.lock` in the session directory; the protocol and its codes; the signature format and the CDR subset (little-endian, aligned from the body's start);
  the limits (64 KB a body, 256 packets queued, 64 names, 256 subscriptions, 64 calls waiting, 30 s for an unanswered call, a call's timeout 5 s by default and 60 s at most); `org.warpine.Error.NoReply`;
  the calls WARPINE.15–28 and 66, their errors (`ERROR_DUP_NAME`, `ERROR_GEN_FAILURE` among them) and `WRPBUSMESSAGE`; `WM_WRPBUS` = 0x0FB0; text as UTF-8; one link per process;
  the policy rules (names under a package's ID, `org.warpine.*` for programs outside packages, no calls to unique names from packages, signals heard as if called); manifest format `"2"` and its `[bus]` keys; `wap new` writing format `"1"`;
  `somidl -s bus`:
  `<stem>_bus.h` and its function names, an operation's arguments as one struct named after it, the bus name from the modules or `businterface`, `nobus`, an exception answered as the error its id names with `.` for `::` (else `org.warpine.Error.Exception`; text:
  the id), `.InvalidArgs`, `.UnknownMethod` and `.NoMemory`, `ERROR_INVALID_DATA` for a reply of another type; the services (step 4):
  `wrpsvc.idl`'s interfaces, objects `/org/warpine/<Name>` and members, `Settings` served by the desktop server and only for colour changes, the Shell's rules for packages (no objects; files in `C:\WARPINE\DATA\<ID>` or its `read` / `write` grants only (ADR-0167 step 3:
  `QueryCaller` to programs outside packages alone, `WrpBusQueryCallerAccess` and `WRPBUS_ACCESS_*`, real host names compared, nothing else of `C:\WARPINE`, `C:\OS2` and `CONFIG.SYS` read only;
  the program by name filters alone, `.TYPE` ignored, only one whose executable is in `C:\WARPINE\APPS`;
  `wrp_wps_start_with_file` and `wrp_wps_program_by_name` exported from `WPSCLS.DLL`), none ending `EXE`, `COM`, `CMD`, `BAT`, `WAP`, `DLL`, `REX`, `ERX`, `PIF` or `SYS`), `org.warpine.Shell.Denied`, a notification's look (8 s, 320 × 96 at the bottom right, at most 8 at once, a package's ID in the title), `WRPBUSMSG.szPackage`;
  activation (step 5) by the caller, outside packages only, the first package by file name, 256 packages looked at, 15 s with a call every 100 ms, the Shell for its two services, the desktop server's `Settings` never started.
- **Code review of 2026-12-06** (ADR-0165, and the limits beside it):
  a package started by another runs only as the starter's own ID or signed by a key already held for its ID; only a `DDEINIT` Warpine gave is let go by `WinDefWindowProc`;
  a package's processes reach the clipboard only while one of their frames is active;
  they may not show, hide, activate, minimize, maximize or restore other programs' windows, delete atoms or drag string handles they did not add, or set the session's system colours;
  a switch entry names its own program's window or none (`PMERR_INVALID_SWITCH_HANDLE`); `network = "client"` binds no chosen port (`SOCEACCES`); `DosSetDateTime` from a package `ERROR_ACCESS_DENIED`;
  a write grant holding `C:\WARPINE` split around it for Landlock; a ZIP name that is a file and a folder refused; a process's bitmaps at most 64 M pels together (`GpiCreateBitmap` / `GpiLoadBitmap` fail past it);
  at most 4,096 conversion objects per process (`ULS_NOMEMORY`); the preprocessor's output at most 4 M tokens per run; a zero-size allocation refused inside Warpine;
  `MCI_SET`'s `MCI_SET_AUDIO` level applied to both channels whatever `ulAudio` names (a channel of its own is not kept).
- **A package's messages kept from other programs** (ADR-0165):
  sends, posts and broadcasts from a package's processes to other programs' windows fail as for a window that is gone, but for the DDE messages (`WM_DDE_FIRST`..`WM_DDE_LAST`); its drags to other programs' windows count as `DOR_NEVERDROP`; `WinSetWindowText` on them fails; queries, positions, the switch list and atoms do not.
- **A package's format** (ADR-0165):
  `format = "1"` in `[package]`, a string; a manifest without it is format 1; a later format refused as needing a newer Warpine, before its other keys; each format's own whitelist of tables and keys, anything else refused.
- **A package's file types as associations** (ADR-0165): `szAssocType` / `szAssocFilter` keep only the whole comma-joined items that fit in 256 bytes; an item holding `,` or `;` is left out, not escaped.
- **CMD.EXE starting a package** (ADR-0165): `NAME.WAP` tried after `NAME.EXE` and `NAME.CMD` in each directory searched.
- **`C:\OS2` kept from a package's guest** (ADR-0165):
  `ERROR_ACCESS_DENIED` for every change in or under it (opening for writing, replacing or creating; folders made, removed; deleting, renaming at either end, copying into it; attributes, times and EAs; CMD.EXE's redirections and joins);
  compared as canonical host paths without regard to ASCII case; the folder made when missing; profiles the program names (`PrfOpenProfile`, `PrfReset`) held, the user and system profiles not;
  `WARPINE_GUEST_READ_ONLY` (`;`-separated OS/2 paths, at most 8) passed to every process it starts, which ends if it cannot keep them.
- **Package signatures** (ADR-0165 step 7 addendum, 2026-12-05):
  the digest (names sorted bytewise, each length-prefixed, with its contents' SHA-256;
  folders and `WAP.SIG` left out), the domain string, `WAP.SIG`'s 104-byte layout, the key file's format, the fingerprint (8 bytes of the key's SHA-256 in four groups), the keys recorded per ID in `$XDG_STATE_HOME/warpine-package-keys` (read only to a package's processes), an unsigned package refused after a signed one, `WAP.SIG` written last by `wap sign`.
- **Executable formats** (ADR-0165): the new header's signature looked for within a file's first megabyte.
- **A package's permissions enforced** (ADR-0165 step 6 addendum, 2026-12-05):
  the host paths a package reaches (its grants, read grants read-only; its data folder; `C:\OS2` read-write and `CONFIG.SYS` read-only for Warpine's own use; a drive grant as its root; missing paths left out); `network = "none"` as refusing `AF_INET` / `AF_INET6` sockets with `EPERM`, `"client"` as refusing `listen`; no network filter under `--gdb`; devices not enforced.
- **Warpine's applications as packages** (ADR-0165 step 8 addendum, 2026-12-05):
  the Text Editor's manifest (`org.warpine.textedit`, version 1.0, `TXT` / Plain Text, read and write on drive C, no network); the command-line tools left as plain programs.
- **Packages in the Workplace Shell** (ADR-0165 step 5 addendum, 2026-12-05):
  `WrpQueryPackage` (WARPINE.65), its structure's field sizes and error codes, the 256 MB bound; a `.WAP` recognised by its extension (and a ZIP signature for `WinStartApp`); a package's icon cached per path for the process's life; `application-x-executable` for a `.WAP` without an icon; at most 256 packages listed in `C:\WARPINE\APPS`; the program objects without a `STARTUPDIR`.
- **A package's programs starting one another** (ADR-0165):
  a program in the package's folder started by `DosExecPgm` / `WinStartApp` runs as the package's file with the program named in `WARPINE_PACKAGE_PROGRAM`, keeps the current directories it was given (the data folder only for the package's own start), and takes the package's spelling of its path; a package's process may read its `.WAP` file only, not the folder holding it.
- **A package's data folder** (ADR-0165 step 4 addendum, 2026-12-05):
  `C:\WARPINE\DATA\<ID>` made with the folders above it at each start where missing; the current drive and directory set to it over what a parent gave; a file in its way ends the start.
- **Running a package** (ADR-0165 steps 2b and 3 addendum, 2026-12-05):
  the mount point `C:\WARPINE\PACKAGES\<ID>` made on the host drive and left there; modules without a host file read whole into memory, at most 64 MB each; the package's DLLs searched before BEGINLIBPATH, while a built-in module's name still wins over a package DLL of that name; two DLLs of one name:
  the first in the package's order; the process's name (`exe_name`) the package's host file, so a program starting its own name starts the package again; help libraries and message files now opened sharing-checked through the drive (`DENYNONE`).
- **A package as a folder** (ADR-0165 step 2a addendum, 2026-12-05):
  changes refused with `ERROR_WRITE_PROTECT` (a write through a read handle and opening a folder:
  `ERROR_ACCESS_DENIED`); files read-only, dated 1980-01-01, without EAs; the mount point made on the drive and not removable while mounted.
- **Warpine Application Packages** (ADR-0165 and its addendum, 2026-12-05):
  the ZIP subset and its bounds (65,536 entries, 1 GB, 1:100 per entry; names without `\\`, `:` or control characters; no overlapping entries; ZIP64 and streaming-written archives refused);
  the deterministic writer (level 9, 1980-01-01, manifest first, then by case-folded name);
  the manifest's tables, keys and value rules (lower-case reverse-DNS IDs up to 64 characters, versions of 1–4 numbers, the devices `sound` / `serial` / `printer`, the network modes, 64 KB / 1,024-byte / 256-string limits);
  a package's DLLs found by file name anywhere in it, one per module name; `wap`'s commands and checks.
- **`KbdXlate` and the services database** (2026-11-24):
  the US layout as the only one, Ctrl on non-letters giving 0, `fsXlate` bit 0 as "complete", an unknown scan code left not final; `getservent` walking the host's services database (read once, at most 4096 entries) and its ordinals TCP32DLL 72–75; `tcp_h_errno` set to `HOST_NOT_FOUND` for every failed lookup.
- **UCONV attributes and strings** (2026-11-24):
  the `esid`s and lengths reported (SBCS PC, mixed DBCS PC, UTF-8 1–3 bytes), the `first` / `other` tables (DBCS trail bytes 0x40–0xFE, UTF-8 lead bytes by length, 0 for bytes that cannot start one), the default attributes (`?` and U+FFFD,
  substitution from Unicode, `DSPMASK_DATA`), `ULS_INVALID` for a short `UniQueryUconvObject` size and an unknown codepage name, and `UniStrToUcs`'s `size` counted in UniChars, a negative size `ULS_INVALID`.
- **MCI system values** (2026-11-24):
  their defaults (master volume 100, speakers on, headphones off, work path `C:\`), `mciQuerySysValue` returning `MCIERR_SUCCESS` / `MCIERR_INVALID_FLAG` and `mciSetSysValue` TRUE / FALSE (the reference's page names BOOL for both), and `mciGetDeviceID` matching aliases only.
- **`VioSetCp` / `VioSetState`** (2026-11-24): 0 as the process's codepage, VIO text decoded with the screen's codepage, intensity values other than 0 and 1 refused.
- **Own ordinals** (ADR-0123, ADR-0173):
  SO32DLL 100 (`select`) and TCP32DLL 100–103 (`htonl`, `htons`, `ntohl`, `ntohs`); the other SO32DLL / TCP32DLL numbers are TCP/IP 4.0's public ones.
  In `tcpip_util.rs` the protocol database (ip, icmp, tcp, udp with upper-case aliases), `dn_comp` never compressing, `ioctl` requests matched by group and number only, and `readv` / `writev` as one receive / send of at most 64 KB.
- **`os2_select`** (ADR-0173, 2026-12-09):
  a negative count, a timeout below -1 or more than 2048 sockets in all is `SOCEINVAL`; a number that is no open socket (a -1 from an earlier call too) is `SOCENOTSOCK`; a NULL array with a count is `SOCEFAULT`; a timeout leaves the array as it was.
- **`mciGetErrorString`** (MDM 3):
  the texts (each code's name in words, `mmpm_errtext.rs`; IBM's are not public), "No error" for `MCIERR_SUCCESS`, a cut text left without a NUL, the device ID checked against the open devices only, and no device-dependent texts.
- **Compatibility chart data** (ADR-0033):
  the VIO / KBD / MOU calls dated 2.0 from the 1.x references; the REXX `Rx*` names left out as 1.x entry points; the SO32DLL / TCP32DLL split by the TCP/IP reference's chapters; MDM dated 3.0 and the sockets 4.0; the H1 (ordinal chronology) dates of `other_api_versions.tsv`.
- **SOM ordinals** (ADR-0070):
  - osFree's numbers for ordinals 1–47 being IBM's, data at 1–19;
  - every version accepted by `<Class>NewClass`;
  - `somSaveMetrics`, `somWriteMetrics` doing nothing;
  - `somConstructClass` (IBM's OS/2 2.0 Toolkit `SOM.H` gives its arguments and purpose): another thread asking for a class being built waits at most 30 s, then builds it itself; the building thread asking again returns at once.
- **SOM sequences and affinity groups** (ADR-0072):
  the ordinals 3338, 3339 and 3409; the sequences' buffers coming from `SOMMalloc` with `_maximum` equal to `_length`, and an empty sequence with a NULL buffer; `_get_somInstanceDataOffsets` in the order the kernel lays out the parts (`SOMObject` first, the class itself last); the first element of `somGetRelatedClasses` when the class that loaded the module is unknown (the oldest of the group).
- **The folder menu bar** (ADR-0129):
  the `MENUBAR_*` values; `MENUBAR_DEFAULT` and the default being off (since round eight S9 the system-wide setting's default, in the user profile's `WrpWPS:Folders` `MenuBar`;
  the three states saved under a key of their own, a state saved before then holding only the old 1 or 0, which reads 0 as the default, as every folder never set saved 0;
  the Menu page's content, as `wpAddFolderMenu2Page` is not described, and the system-wide choice on it, as `WPSystem`'s pages are not in libwps); the pull-downs' items;
  the Selected items' `0x5000` offset and the bar items' ids from `0x4F00`.
- **`printf`'s `%a`** (ADR-0098): glibc's choices where C99 leaves the form open (a normalized leading 1, subnormals as `0x0.…p-1022`, a rounding carry as `0x2`).
- **REXXUTIL's last functions and their PMWP calls** (ADR-0084):
  SysWaitNamedPipe's timeout in milliseconds (the reference says microseconds); SysSaveObject's flag taking TRUE / FALSE / 1 / 0;
  `WinSaveObject` with no Workplace Shell running answering TRUE for an object the profile records or a file's handle, an object awake in the caller's own libwps not reached, no shell started for it;
  `WinSetFileIcon` refusing `ICON_RESOURCE`, a `cb` below 28, data that does not decode as an icon, with `PMERR_INVALID_PARAMETERS` / `PMERR_RESOURCE_NOT_FOUND`; SysGetMessage looking in `C:\` first.
- **A sort per folder view and the sort class** (ADR-0144, S6):
  one sort for the icon and tree views and one for the details view; `wpSetFldrSort`'s `ulView` 0 meaning both, `OPEN_CONTENTS` / `OPEN_DETAILS` one, any other refused;
  `CLASSFIELDINFO.pfnSort` called as `LONG EXPENTRY (PVOID, PVOID)` with a string field's two strings or pointers to the two values, below 0 for the first first; objects not of the sort class after those that are;
  a class change keeping each view's field by its title; the state keys 11 and 12.
- **A folder's View, Include and Background pages** (ADR-0144, S5):
  the `BACKGROUND_*` / `USE_GLOBAL_COLOR` values (0, 1, 2; 0, 1; -1);
  the icon view formats as container views (non-grid `CV_ICON`, flowed and non-flowed `CV_NAME` with and without `CV_FLOW`), `GRIDDED` taken as non-grid, `INVISIBLE` not taken;
  include filters by title patterns only, for the icon and details views;
  the background in icon views only, a normal image centred, a scaled one stretched to 1 / scale factor of the view and tiled, small images tiled into a 128-pel tile first;
  `.BMP` files only (uncompressed, 1 / 4 / 8 / 24 bits, at most 16 MB and 8192 pels a side); PM's sixteen colours on the page; the pages' layouts, order (View, Include, Sort, Background above File) and the Sort page's help panel;
  the state keys 4–10.
- **WE class DLLs' names** (ADR-0189): the WE `WPSCLS.DLL` and `SOMIR.DLL` keep the 32-bit DLLs' module names, told apart by their format.
- **A data file's Menu page and own associations** (ADR-0144):
  the page's layout, labels, place below the File pages and the File pages' help panel; program objects only, at most 16;
  the handles kept as a comma-separated hexadecimal list under `wpSaveString`'s class `WPDataFile`, key 1, in `WARPINE.WPSTATE`, malformed items skipped;
  `wpQueryAssociatedProgram` giving the first still a program (`*pulHowMatched` 0, the match empty) before type and filter matches; Open as listing them first; no Menu page for a folder; the Shell's package lookups ignoring them.
- **A program's Session and Association pages** (ADR-0144):
  the pages' layouts, labels and order (Program, Session, Association above Window); the Program page's help panel for both; `PROG_DEFAULT` shown as the PM session; only PM, OS/2 window and full screen offered;
  the start state kept as the `MINIMIZED` / `MAXIMIZED` flags and reported as `swpInitial.fl`; only the predefined `.TYPE` values available; duplicate types and filters, and filters holding a comma, refused; Default clearing the associations.
- **The File pages and Template** (ADR-0144): the pages' layouts and what goes on which page; the subject's 40-character limit; dates as `YYYY-MM-DD HH:MM:SS`; `.COMMENTS` written as a one-entry `EAT_MVMT`.
- **The Drives folder** (ADR-0129): the disks' object IDs `<WRP_DRIVE_X>`; the titles "Drive X" and the class title "Disk"; a disk's default view `OPEN_CONTENTS`; the drives listed being `DosQueryCurrentDisk`'s map.
- **An idle VIO window's poll** (ADR-0052): 100 ms once the screen has been quiet for a second, 30 ms otherwise, never past the cursor's next blink.
- **Every mix at a display scale** (ADR-0159): mixes applied to the host copy's pixels, each pixel painted once.
- **Patterns and line styles at a display scale** (ADR-0159): each pattern bit and style step `dp` host pixels (`floor(host / dp)`); a styled line as `round(dp)` parallel one-pixel lines.
- **Arcs through their exact points at a display scale** (ADR-0159): `f32` points, at most `MAX_SHAPE_POINTS`, each mapped to the cell centre of its position.
- **Arcs, areas and wide lines at a display scale** (ADR-0159):
  points mapped to cell centres (rounded down) or, by the top-left rule, to `g(x)` and `g(y + 1) − 1`; widths `round(width · dp)`; only solid outlines and fills drawn again.
- **`--gdb unix:PATH`** (ADR-0102): the `unix:` prefix, mode 0600, an existing file refused unless it is a socket nobody listens on (2026-12-10), the file removed once the one client is in, where the sandbox lets the program: in the runtime directory it stays, and the next run replaces it.
- **The frames behind the high-memory area** (ADR-0210):
  `[high-memory] frames`, `WARPINE_HIGH_MEMORY_FRAMES`, 1 to 512 GB, 3 by default; regions of 4 GB from guest-physical 16 GB, added at a commit; the setting lowered to what the session's memory limit, its cgroups and the machine's memory leave one program, and to what its physical addresses reach.
  Past 36 bits a program's CPUID names the width its memory needs, not the machine's (ADR-0242).
- **The high-memory area's setting** (ADR-0210): `[high-memory] area`, `WARPINE_HIGH_MEMORY_AREA`, gigabytes as `64G`, 1 to 512, 64 by default.
- **Manifest format 4** (ADR-0211): `files`' syntax and its `:ro` default, the named folders' places on drive C, the loopback level.
- **The file portal and the permission store** (ADR-0211):
  `WrpGrantFile` (WARPINE.46), `WRP_FDS_KEEPBOX` / `WRP_DID_KEEP_CB`, the Shell's `ChooseFile`, the store's file format and place, a package's first process opening the file, `once` grants ending with the package's runs.
- **`CONFIG.SYS` kept from confined programs** (ADR-0211): never granted, never changed by a package or a program with a permissions file, whatever drive they were given.
- **A program's permissions file** (ADR-0211):
  its name and place (`PROG.PERMISSIONS` beside the program), its table and `execute-protection`, no `[bus]`, what the program keeps (the user's profile) and loses, a bad file refusing the start.
- **Dangerous grants** (ADR-0211):
  which grants count (a drive to write, the network served), their names, the first-start question through the Shell's `ConfirmGrants` and its wording, the refusal without a desktop, `warpine --allow-grants`, the broker's 15 minutes for calls a person answers.
- **Package overrides** (ADR-0211):
  the `[package-N]` tables, the grant words, a denial dropping a grant that holds the denied place, `deny-grant` / `allow-grant` / `forget-grant`, `WrpQueryPackageGrants` (WARPINE.47) and its text.
- **Saved pointer settings** (ADR-0204): the `WrpPM:Pointer` record, read at a program's first message queue.
- **A vetoed `WM_CREATE`** (2026-12-18):
  the window `WinCreateWindow` discards gets no `WM_DESTROY` and no other call; the *PM Reference* says only that it is discarded. Round twelve P1:
  `WinCreateStdWindow`'s client answering TRUE has the frame destroyed the same way (with no calls) and the call return NULLHANDLE with `*phwndClient` NULLHANDLE;
  a dialog template's item answering TRUE is left out of the dialog (discarded at once, its children with it before they are asked; the focus moved on if it was to get it), the dialog made without it;
  `WinStartApp`'s options a refused standard window took wait for the next frame; a `WM_CREATE` left by a C++ exception keeps its window.
- **`WM_CREATE`'s `CREATESTRUCT`**:
  built below the caller's stack, valid during the call only; for a standard window's client `hwndInsertBehind` `HWND_TOP`, no text, control data or presentation parameters, the class the call's string;
  a dialog template's items' pointers (`pCtlData`, `pPresParams`, `pszText`, `pszClass`) into the template in the program's memory (an atom's class as `0xFFFFxxxx`), NULL for a part past what was read, and their `WM_CREATE`s sent in item order, each as its item is made and before the next one is, all before `WM_INITDLG`;
  a refusing item's children in the template are not made; a notebook page's items are asked the same way before the call that loads the page returns, and before the notebook's owner hears `BKN_PAGESELECTED`;
  an item that takes the focus in its `WM_CREATE` keeps it; the dialog's title controls and the user's kept colours (ADR-0208) come after the items.
- **Metafiles as recorded pictures** (ADR-0212, accepted 2026-12-18): the stored form, the play options taken and ignored. Step 1 built:
  the page's size (the PDF printer's, 794 × 1123 pels) and its white start, the handles' values (from `0x4D460001`), 64 metafiles a process, `pszComment` as the description (at most 253 characters).
  Step 2 built:
  a metafile plays through the target's transforms, pel for pel by default (not scaled to the target's page); the page's white is not drawn, so white a recording drew is lost and smoothed text keeps pale edges; at most 13 options read, `PMF_RESET` as `GpiResetPS(GRES_ALL)`, `*plSegCount` 0, never `GPI_HITS`.
  Step 3 built:
  the stored form (signature `WRPMETA\x1A`, a 28-byte header, a deflated RGB picture, at most 4096 pels a side and 4 194 304 in all), a save that replaces no file, bits set in parts playing nothing until they are whole (ADR-0250), and each refusal's error.
  Step 4 built:
  `CF_METAFILE` between programs as the stored form through the desktop server, at most 96 KB (a longer one stays with its program), the clipboard freeing the handle set on it; `wpPrintMetaFile` on one page, a file taken for a metafile by the type `Metafile` or, without types, the extension `.MET`.
  After the review:
  `PMERR_METAFILE_IN_USE` for deleting or saving the clipboard's metafile, a clipboard picture of at most 1 048 576 pels built by a reader, set bits kept as written.
- **Application permissions** (ADR-0211, accepted 2026-12-18):
  the whole vocabulary (format `"4"`'s `files` and its named folders and suffixes, `network = "loopback"`, the device names, `NAME.PERMISSIONS`), the default sandbox as stated, the store and the overrides; steps 1 to 6 built.
- **Structures that begin with their size** (ADR-0246): a longer one taken only when the rest is 0, one Warpine fills told how much was filled; `ERROR_NOT_SUPPORTED` from a call that has ended.
- **PM calls' copies kept by stack depth** (ADR-0210): a call's copies freed once the thread's stack pointer is above the call's (PMGPI's strings only since round twenty-three).
- **PMWIN calls' pointers taken whole** (ADR-0213, Warpine's own):
  which arguments a handler takes at the program's width (`PM_WHOLE`); a string in memory that is none read as empty at both widths (`WinSetWindowText` sets an empty text); a menu template in the reservation area read as far as it is the program's memory; `HK_FINDWORD`'s hooks not called for a text there; a `DDESTRUCT` or an error-information block named outside memory below 4 GB failing the call.
- **Calls into a WE program** (ADR-0188, Warpine's own):
  a `DDEINIT` given to another program is written at the sender's width, with room for the wider layout (so a 32-bit program's names lie 8 bytes past its 16-byte structure there, not directly after it), and rewritten in place at the receiver's when its message arrives, told by its `cb` (16 or 24);
  `WinSetHook` refuses the hook kinds Warpine calls for no program (`PMERR_INVALID_PARAMETERS`).
- **Stand-ins released with their memory, and the last calls' pointers** (ADR-0213, Warpine's own):
  a stand-in is released when `DosFreeMem` frees the object of the area its address lies in, and a word still holding it names no memory; a released step is given out again only once none is left that was never used, and from then on a stale word may name other memory of the program's own.
  `ICONINFO`'s pointees are its file name as a string and its icon bytes by `cbIconData`; the standard dialogs follow stand-ins for the strings and lists their structure names; `DrgSendTransferMsg`'s message parameters are values of 32 bits, as a `DRAGTRANSFER` is memory only Warpine gives, below 4 GB.
- **Types wide enough for a pointer** (ADR-0214, Warpine's own):
  `ULONG_PTR` / `LONG_PTR` as `unsigned long` / `long` in i386 code; `PFNTHREAD`'s `ULONG_PTR` parameter; `OWNERITEM.hItem`, `MENUITEM.hItem`, `BOOKPAGEINFO.ulPageData` and `DELETENOTIFY.ulAppPageData` as `ULONG_PTR` in a WE program (their 64-bit layouts), kept as values and given back whole.
- **Structures and what they name in the reservation area** (ADR-0213, Warpine's own):
  a structure a WE call converts is read and written back where it lies; what its pointers name is copied below 4 GB as long as `we_convert.rs`'s `POINTEES` says (a `PROGDETAILS`' strings, its environment up to an empty string;
  `PRFPROFILE`'s buffers by their lengths; a `DEVOPENSTRUC`'s strings, its driver data by the length in its own first field, at most 64 KB; a `POLYGON`'s points by its count;
  `HELPINIT`'s strings), 1 MB in all, an unreadable one no memory for the handler; a help table kept as a stand-in and read when help is asked for.
- **Stand-ins released by their keeper** (ADR-0213, Warpine's own):
  a stand-in's keepers are the window a message to a built-in control went to, a help instance for its tables, the window `WinCreateHelpInstance` returns, the built-in classes' procedure's window;
  a window's destruction releases what only it (and its children) kept; `somFree` releases the runs for the object's address;
  SOM's and the bus calls' arguments go with the call and the calls it makes into the program, but those SOM's tables hold (round forty-six:
  objects, `ClassData`, the repository, the class manager, a `somVaBuf`'s header); an object in freed area memory is no object; the standard dialogs' structures have no keeper and stay until their memory is freed; a pointer only followed (a record's text) takes no stand-in.
  `GpiQueryMetaFileBits` / `GpiSetMetaFileBits` take their buffer where it lies.
- **Stand-ins in SOM and the bus calls** (ADR-0213, Warpine's own):
  a WE program's pointer into the reservation area is a 32-bit stand-in inside SOM's kernel and the bus calls; an object placed there by `somRenew` gets a run of stand-ins as long as its class's instance size; `somvalistGetTarget`'s `unsigned long` is raised as a pointer; WARPINE's other calls' lengths (`we_sized.rs`) are Warpine's reading of its own handlers.
- **Lengths of PM calls' copies** (ADR-0213, Warpine's own):
  how far each PMGPI, PMSHAPI, PMSPL, PMDRAG and PMWP call reaches through a pointer into the reservation area is `we_sized.rs`'s reading of the call (a count times a unit, a structure's own `cb`, a bundle by its type); a copy is at most 1 MB, and room stated for an answer counts as 1 MB when it is more; a `DRAGINFO` there is no memory.
- **Stand-ins for kept pointers and whole message pointers** (ADR-0213, Warpine's own):
  a pointer into a WE program's reservation area that Warpine keeps as a 32-bit word is a stand-in in `0xF810_0000`..`0xF910_0000` (`we_alias.rs`:
  256 addresses each, at most 65536 a process, never forgotten), raised back to the program's address wherever Warpine raises a pointer, so an integer of that range kept in a window word reads back as an address once such a stand-in exists;
  `WinSetWindowPtr` keeps the pointer whole beside a word holding its low half, a word set since winning; `WinBroadcastMsg` gives a built-in window no memory for such a pointer; a built-in handler not converted fails it as no memory.
- **VIO, KBD and MOU calls' copies** (ADR-0213, Warpine's own):
  `we_sub.rs`'s lengths (a state request 6 to 38 bytes by its `cb`, `KbdStringIn`'s line at most 255, a text pointer's shape 4); a length read once to size a copy and again by the handler; one place given twice in the area refused.
- **TCPIP64's native calls** (ADR-0213, Warpine's own):
  a buffer sized by a `socklen_t`'s place taken as at most 4096 bytes; names, texts and an interface list in the reservation area as at most 64 KB; a send or receive there moving at most 64 KB a call, as below 4 GB; a buffer shorter than its stated size failing with `EFAULT` where the size runs into memory that is none; `ifc_len` written back and `ifc_buf` left.
  A written copy that cannot be written back leaves the handler's result (the call has acted).
- **One refusal rule for WE calls** (ADR-0213, Warpine's own):
  a pointer past 4 GB that is no memory is `NO_MEMORY` (0xF8000000) to a native call's handler, which fails it as one below 4 GB; the copying's limits answer `ERROR_INVALID_PARAMETER`;
  a string with no NUL it could reach is its first 4096 readable bytes; a refused call giving a pointer answers NULL;
  `DosFreeMem` / `DosSetMem` of an address past 4 GB that is no block answer `ERROR_INVALID_ADDRESS`; a stack slot that cannot be read refuses the call;
  a zero-length buffer that is no memory is the handler's to judge.
- **Stage 3b's last calls** (ADR-0213, Warpine's own):
  a sub-allocation pool in the reservation area kept by its 64-bit base, its memory a block's of the program's (`ERROR_INVALID_PARAMETER` otherwise), `ERROR_DOSSUB_OVERLAP` for another area pool's memory, ending with its memory's `DosFreeMem`, never shared;
  `DosListIO`'s entries of 56 / 60 bytes in a WE program, read and written where they lie, two reads into one buffer made one after the other;
  `DosLoadModule`'s handle place written after the initialization, left when it went meanwhile.
- **Stage 3b's native calls** (ADR-0213, Warpine's own):
  a queue's element keeping its data's address at 64 bits, and another process's queue refusing one past 4 GB with `ERROR_INVALID_PARAMETER`; a muxwait's records sized by the count or its place, at most 64;
  a UCONV conversion's `size_t` places read at 8 bytes in a WE program, an input count past what one call converts answered `ULS_INVALID` and room past 32 bits taken as room;
  `UniCreateUconvObject` answering `ULS_INVALID` for a name it cannot read; a message table's 8-byte entries.
- **DOSCALLS' native calls of stage 3a** (ADR-0213, Warpine's own):
  a WE program's `EAOP2` read at 24 bytes with each list as long as its `cbList`; a pointer's place written whole after the handler wrote its low half;
  an address in the reservation area given to `DosGetSharedMem`, `DosGiveSharedMem` or `DosFreeResource` answered as one that is no such block; `DosQueryMemState` there from the area's page states;
  `DosEditName` failing with `ERROR_INVALID_PARAMETER` for a name it cannot read, and `DosSetRelMaxFH` for a count.
- **Copies of strings inside one another, and pointers returned into a copy** (ADR-0213, Warpine's own):
  a WE call's string in the reservation area that begins inside an earlier string argument's copy shares that copy; `WinNextChar` and `WinPrevChar` return the program's address for a pointer into their string's copy, and no other call's result is mapped so.
- **`WRP_OBJ_AREA`** (ADR-0213, Warpine's own):
  a `DosAllocMem` flag, 0x40000000, above the bits Open Watcom's `bsememf.h` defines for the memory calls;
  a WE program's block from the reservation area and nowhere else, `ERROR_NOT_ENOUGH_MEMORY` where the process has no area, `ERROR_INVALID_PARAMETER` with `OBJ_TILE` and for a 32-bit program;
  `OBJ_ANY` alone is the pool, then the area when the pool has no room for the block, but not for a tiled one.
- **The memory calls with 64-bit sizes** (ADR-0210, Warpine's own):
  `WrpAllocMem`, `WrpSetMem` and `WrpQueryMem` (WARPINE.48 to 50), their names, ordinals and prototypes, the size behind a pointer to a `ULONGLONG`; `WrpAllocMem` writing the size given back;
  `ERROR_NOT_ENOUGH_MEMORY` for 4 GB or more anywhere but a WE program's reservation area; `ERROR_INVALID_ADDRESS` for `WrpSetMem` with a size past 4 GB on a block below it; `DosQueryMem` answering `0xFFFFF000` for a run of 4 GB or more;
  `ERROR_INVALID_PARAMETER` for `WrpAllocMem` with one place for the size and the block's address.
- **Native 64-bit pointers** (ADR-0213):
  Warpine's own design; a pointer that is no memory answers `ERROR_INVALID_PARAMETER` (or the call's own code), as a bad 32-bit pointer does; past 4 GB a buffer that is copied must be readable for its whole declared length (at most 1 MB) and overlapping outputs are refused, where below 4 GB the handlers take only what they use.
- **Sizes from the types** (ADR-0210, second slice):
  `gen_api`'s own layout of the SDK's structures, and its list of array parameters (`ARRAY_PARAMS`, removed in round twenty with the copies it sized), read from DOSCALLS' prototypes;
  since round fourteen W1 each entry's length (a count, a length in bytes, a count behind a pointer, one record) and whether the call writes it, read from the Control Program Reference's parameter pages,
  an array whose length passes 1 MB refused (`BOUNCE_BUFFER_MAX`) with `ERROR_INVALID_PARAMETER` (in place of the call's own answer, as `DosCreateMuxWaitSem`'s `ERROR_TOO_MANY_SEMAPHORES`), one address given with two lengths refused,
  `DosExecPgm`'s argument block and environment copied as lists of strings, a buffer of bytes' length named `cch` as well as `cb`.
- **The generated buffer marks** (ADR-0210):
  a buffer paired with its length by their names (`p…` with `cb…`), a string only read as a `PCSZ` or `const char *`, copies capped at 64 KB a string and 1 MB a buffer, DOSCALLS' calls only.
- **`--gdb` in WE's reservation area** (ADR-0210):
  a page with a frame read and written whatever its access, an untouched committed page read as zeros and not written (no frame is taken for a debugger), a read stopping at the first page no block commits.
- **VIO box-drawing characters as shapes** (ADR-0178): lines `round(h / 16)` thick, double lines that far apart, the meeting rules, shades as 25 / 50 / 75 % blends.
- **VIO text in IBM Plex Mono** (ADR-0178, 2026-12-09): at fractional scales only by default; the advance rounded up to the cell, `│`'s span centred on it; `WARPINE_VIO_FONT`'s values.
- **The icon library rendered on demand** (ADR-0177, 2026-12-09):
  renders at `round(size × dp)` from the source Breeze draws nearest at or above it (32 at least for a small colour icon); 256 renders cached per process, all dropped when full; 1 MB and 512-pel limits; the system icons' mini forms from their 32-pel form's 64-pel render.
- **Workplace objects across threads** (ADR-0191 addendum on lifetime, 2026-12-12):
  a populate moves an object located elsewhere into its folder (the last one wins); `wpFree` frees an object other threads hold locked, not waiting for their unlocks; an orphaned view asks nothing of its object.
- **Named icon packs** (ADR-0194, 2026-12-12): the `tango:` / `oxygen:` prefix and its separator; the category order shared with Breeze; names not drawn at both sizes left out; no renders at display scales.
- **The icon library** (ADR-0164, 2026-12-05):
  the pack format; the category order, the source chosen per size and the colour sources at 16 pels; `WrpLoadIcon` (WARPINE.11), its size rule (16 up to 24, else 32; 0 = 32) and `PMERR_RESOURCE_NOT_FOUND`.
- **The desktop presented at the scale** (ADR-0159, step 2a): letterboxed logical presentation; nearest at whole scales, linear at fractional ones; the primary display's content scale for the server.
- **The Workplace Shell's desktop** (ADR-0190, 2026-12-11):
  `WrpSetDesktopWindow` (WARPINE.37) and its rules (the installed shell only, `ERROR_ACCESS_DENIED` / `ERROR_INVALID_HANDLE`, 0 giving the place up); `Update::desktop` (desktop protocol 20);
  the desktop as `C:\Desktop`'s folder whatever its class, its icon view without chrome at the screen's size on `SYSCLR_BACKGROUND`; `WPSHELL /DESKTOP` rather than a default;
  `WPSHELL.SVC` (`start = "session"`, `restart = "on-failure"`, no `provides`);
  the Shut down item (id 0x4E00, "Shut down...", in place of Close on the desktop's open-view menu) sending `WM_SAVEAPPLICATION` then `WM_CLOSE` to every other program's switch entry, the shell ending with code 0.
- **Shared memory, semaphores and tables for the whole login** (ADR-0163, ADR-0049 / ADR-0050 addenda):
  the thread directory `warpine-threads-<uid>` (`-<uid>-<pid>` with `WARPINE_SESSION=private`);
  the segments handed over on `segments.sock` by the holder of `segments.lock` in `warpine-threads-<uid>-services`, as two packets (`WSEG`, version 1, `A` / `S`); a 2-s deadline, 500 ms left to a live member taking over;
  packages' processes never serving; a newcomer nobody answers making segments of its own; THREADS= counted per login.
- **Process ids in the login session** (ADR-0163): the counter `os2-pids` in the session directory and the three-field member record; 42 for a first program only when no live program has it.
- **The Workplace Shell's library icons** (ADR-0164): which icon each class shows; the extension table; at most 64 icons kept per process.
- **The session's HiDPI scales** (ADR-0159): the bounds 1 to 4; thousandths in `Welcome`; an out-of-range override ignored rather than clamped.
- **The desktop server's GPU path** (ADR-0161):
  the budget `max(4 × desktop pels × 4 bytes, 256 MB)` and least-recently-drawn eviction; 64 stale areas per pixmap before a whole upload; every texture dropped on a full composite.
- **One session per login** (ADR-0163, 2026-12-05): the directory `warpine-pipes-<uid>`; `WARPINE_SESSION=private`; the systemd scope staying per process tree (shared memory, shared semaphores and THREADS= until 2026-12-11).
- **The Workplace Shell process** (ADR-0162, 2026-12-04):
  its name and place (`WPSHELL.EXE`, `C:\WARPINE\SHELL`); `libwps` as `WPSCLS.DLL`; the pipe `\PIPE\WARPINE\WPS` and its message format; the 5-s timeout; making every recorded object at the start; `WPSHELL /Q`;
  started on demand (2026-12-05) by `WinOpenObject` only, from `C:\WARPINE\SHELL\WPSHELL.EXE`, waited for up to 15 s, its output discarded; no second shell started while the one a process started still runs;
  only the program installed as `C:\WARPINE\SHELL\WPSHELL.EXE` able to create its pipe, that folder kept from every guest (ADR-0162, before, any program could create it first);
  `WinMoveObject` / `WinCopyObject` / `WinCreateShadow` as requests 6–8 to the shell, the moved object's (new) handle as `WinMoveObject`'s answer, `ulReserved` ignored.
- **The Workplace class registry** (ADR-0130):
  the classes kept in the user profile (`WrpWPS:Classes`); the SDK's classes listed first with the module `PMWP`, and refused for registering and removal; a class registered again taking the new DLL; `WinEnumObjectClasses` with too small a buffer giving FALSE and the size needed; at most 1024 classes, names of at most 259 bytes without control characters.
- **Abstract objects' folders** (ADR-0130):
  the table `WrpWPS:Locations` (handle to the folder's file handle); a system folder's location recorded by its path's handle before the directory exists; a folder listing its abstract objects when populated with all objects.
- **Program objects for the installed applications** (ADR-0150):
  made by the Workplace Shell process at each start (`CO_UPDATEIFEXISTS`), with the IDs `<WARPINE_APP_<NAME>>`, in Productivity (`<WP_TOOLS>`, `C:\Desktop\System\Productivity`), titled from the shell's own table or the directory's name; an uninstalled application's object removed at the shell's next start (only objects with these IDs).
- **The disks' Details page and methods** (ADR-0129):
  the page's layout and sizes in kilobytes; a host directory's lock status (media present, unlocked, no locks) and `NO_ERROR` for lock and eject; `wpQueryDisk` not locking the disk it gives.
- **A disk's Check disk** (ADR-0129): `WPMENUID_CHKDSK` 0x27; the report's wording and contents; its bounds (65536 entries, 32 levels); no Lock, Eject or Format item for a host directory.
- **File objects' handles** (ADR-0130):
  the `0x0003xxxx` range, given in order from `0x00030001`; the name matched without regard to case; `WinQueryObjectPath` writing nothing when the buffer is too small, and FALSE for an abstract object's handle.
- **File handles following `DosMove`** (ADR-0130):
  the host's `DosMove` re-keying the handles of what moved (every handle under a moved directory); a handle the new name had before dropped; names given to `WinQueryObject` with `.` or `..` not matched by a move.
- **Unique names** (ADR-0129):
  a copy or new file whose name the folder has numbered `Name (2).ext`, `Name (3).ext` … (the number before a file's extension, at the end of a directory's name; up to 9,999); a new object's title numbered with it; a numbered copy titled by its name (the copied `.LONGNAME` dropped).
- **Presentation parameters and static text** (2026-12-02):
  `WM_PRESPARAMCHANGED` sent to other threads' windows by a send across threads (posted before); `PP_HILITE*`'s default the system selection colours (white on dark grey since the ADR-0149 addendum);
  a list row as high as its face's line, no leading; `DT_WORDBREAK`'s breaking rules, a line break in the text starting a new line, and the block of lines placed as one line would be (from the top when taller than the control).
- **`WPShadow` and `WPDesktop`** (ADR-0129):
  the link kept as the object's handle (a shadow of an object without one refused); a shadow of a shadow linking to the original; the menu's other items acting on the object;
  `wpSetTitle` on a shadow renaming the object only once the shadow is made; a `SHADOWID` shadow without `TITLE` taking the object's title; the desktop at `C:\Desktop`, made on the first `<WP_DESKTOP>` request;
  `wpIsCurrentDesktop` comparing paths.
- **`WPProgram`** (ADR-0129):
  the DOS and WIN-OS/2 `PROGTYPE`s kept as `PROG_DEFAULT`; `SET` replacing an earlier value of the same name; the title taken from `PROGDETAILS.pszTitle` when given; the details' strings packed after the structure; a second open starting another copy (no switch to the running one); `NOAUTOCLOSE` kept, not applied; the class's title "Program" and `SPTR_PROGRAM` icon.
- **Folder views** (ADR-0129):
  an object's record allocated by each container (not one core record shared by all), the object kept after the `MINIRECORDCORE` (`OBJECT_FROM_PREC`); `OPEN_TREE` / `OPEN_DETAILS` values;
  the view's client holding the container (id 1) rather than the container being the frame's client; the tree view two levels deep, filled at once; the details view's columns being `WPFileSystem`'s (and its parents');
  `WPObject`'s icon / title / class and `WPFileSystem`'s name / size / last write columns; the details data kept in each record (at most 128 bytes, else none); the views' titles.
- **`WPObject`'s pop-up menu** (ADR-0129):
  the `CTXT_*`, `MENU_*` and `WPMENUID_*` values; `MENU_NODISPLAY` as a flag or'ed with the type; only the items whose actions exist (Open, Delete, Close while a view is open); the items' texts and order; the class's items after the standard ones; `wpInsertPopupMenuItems` leaving a resource item's submenu out; `wpDelete` without confirmation from the menu.
- **Help for objects and the help window** (ADR-0143, 2026-12-02):
  - the help libraries' search order: as given, `HELP`, then built in; the first library with the panel wins;
  - the help window: its look (440 × 320, centred) and one window per instance, hidden rather than destroyed;
    its caption, the instance's title, a dash and the panel's title with the number in brackets (OS/2 shows each panel as a titled window inside the help window);
    at least 200 × 160 pels, at most the desktop's size;
  - what a help instance answers (`help_instance.rs`):
    `HMERR_NO_MEMORY` for a string or rectangle that cannot be read, `HMERR_HELPTABLE_UNDEFINE` for `HM_CREATE_HELP_TABLE` without a table, `HMERR_OPEN_LIB_FILE` for no library's name, `HMERR_PANEL_NOT_FOUND` for `HM_DISMISS_WINDOW` with nothing shown;
    `HM_QUERY` giving the one viewer for what it shows and 0 for lists Warpine has no window for;
  - the help viewer (ADR-0146):
    the link colour and selection box, the keys (Tab between links, Backspace and Esc back, Esc hiding the window with no page to go back to), a history of 64 pages, a margin cell as wide as the system face's `0`,
    `:color.` indices drawn in the default colour table's colours (a foreground colour replacing a link's), the scroll bar's look and place, and `HM_INFORM` going to the active window, else the associated one;
    a launch link's command read as the object, a space, then the data (wipfc's layout), started as a default-type program with no notify window;
    `:font.` sizes as points at 96 dpi, each row as tall as its own tallest face and its runs on one baseline; another library named by a link found as the instance's libraries are (as given, `HELP`, built in);
  - `HM_PANELNAME` also finding `id=` names;
  - panel text read as codepage 850;
  - the panel numbers in `WPHELP.HLP` (100 to 140) and its text;
  - one help instance per library per process in `libwps`;
  - the Help item after Open showing the default panel, with no submenu (Help index, General help, Using help);
  - the help panel and library saved with the object's state.
- **Settings notebooks** (ADR-0144, 2026-12-02):
  - the pages' contents and layouts, their order (each inserted first) and the first page turned to;
  - changes applied at once; what Undo (the page's first values) and Default (the class's; the Program page clearing parameters and directory) restore;
  - the notebook buttons' commands going to the top page, and Help showing the page's panel;
  - the system's button appearance (minimize) and minimize behaviour (the desktop); "viewer" meaning the desktop; a `MINWIN_HIDDEN` view hiding on `SC_MINIMIZE`;
  - `DEFAULTSORT` counting only the sortable fields (0 the title); one sort per folder for all its views; views sorted when filled even with `ALWAYSSORT=NO`; equal records ordered by title;
  - the values of `SETTINGS_PAGE_REMOVED`, `HIDEBUTTON` / `MINBUTTON` / `DEFAULTBUTTON`, `MINWIN_*` and `WPSETTINGS_*`;
  - the default page size (220 × 150 dialog units);
  - a page's `WM_INITDLG` arriving after the open returns.
- **Folder and title-bar menus** (ADR-0129): the open-view menu's items, order and IDs; Refresh adding new entries but leaving gone ones; the title-bar pull-down dropped from the client's top left.
- **`DosMove`** (2026-12-02): `ERROR_ACCESS_DENIED` for an existing target; `ERROR_DIRECTORY_IN_CDS` for the calling process's current directories only. (The profiles' own saves still replace their file.)
- **Frame controls as windows** (ADR-0142):
  `FID_MINMAX` holding one `SC_HIDE` / `SC_MINIMIZE` / `SC_MAXIMIZE` item per button (no `SC_RESTORE`); a control counting while it is the frame's child, visible or not;
  `WM_FORMATFRAME`'s order (system menu, title bar, min / max, menu, scroll bars, client); `FCF_SIZEBORDER` / `FCF_DLGBORDER` / `FCF_BORDER` paired with `FS_SIZEBORDER` / `FS_DLGBORDER` / `FS_BORDER`;
  `TBM_SETHILITE`'s highlight holding until the frame's activation changes.
- **The folder picker** (ADR-0129): the Copy / Move / Create shadow dialog, its layout and root (C:\ only), the new name applied as the title, the picker modeless, `WA_ERROR` on a failure.
- **Container grid squares** (2026-12-02):
  squares numbered from 1, row by row from the upper left; `CM_SETGRIDINFO`'s repaint not moving records; `CMA_USER` going on past the grid when the available squares run out; `CN_GRIDRESIZED` in every view, its first size not told; at most 4096 squares through `pGrid`.
- **`WinAlarm`** (ADR-0141): Warpine's own sounds for `WA_WARNING`, `WA_NOTE` and `WA_ERROR`; playing without waiting; TRUE with `SV_ALARM` off or without audio.
- **Icon positions** (ADR-0129):
  the `.ICONPOS` EA's layout (`EAT_BINARY`, entries back to back); `WPAbstract`'s identity part (its handle in hexadecimal); positions stored when the icon view closes; `CCHMAXSTRING` 256; `ICONPOS=x,y` kept in memory only; the next icon position kept but unused by the views.
- **System folders, the tree, sorting** (ADR-0129):
  the system folders' places and titles (`C:\Nowhere`; `System`, `System Setup`, `Startup`, `Drives`, `Templates`, `Information` under the desktop); the Drives folder a plain folder; a tree view one level ahead of what is shown; folder views sorted by title without regard to case (now the default sort, ADR-0144).
- **Copying folders** (ADR-0129): the tree copied file by file with `DosCopy`, the subfolders without their own saved state (it may hold object IDs); a copy into the folder itself refused.
- **`WPObject`'s copying and moving** (ADR-0129):
  a copy taking the state through `wpSaveState` / `wpRestoreState`, dropping the object ID, made by `wpclsNew` with the original's title; a non-file object's move changing only its folder and the folders' content.
- **`WPObject`'s views and icons** (ADR-0129):
  the `USAGE_*`, `VIEWSTATE_*` and `CCVIEW_*` values; `CCVIEW_DEFAULT` meaning off; the in-use list in insertion order, refusing an item already on it; `wpOpen` of `WPObject` opening nothing; `wpSwitchTo` as show, top and activate;
  `wpClose` sending `WM_CLOSE` to at most 64 views; the frame title "<title> - <view title>"; `wpclsQueryIcon` giving `SPTR_FILE`; a changed title not reaching open views' frames.
- **The Workplace Shell's `WPObject`** (ADR-0129, 2026-11-25):
  the release order and instance data; the values of `OBJSTYLE_*`, `CLSSTYLE_*`, `OPEN_*`, `OK_DELETE` / `NO_DELETE` / `CANCEL_DELETE` and `WP_MAX_TITLE`;
  setup keys matched without regard to case, `NOSHADOW` as `OBJSTYLE_NOLINK`, `DEFAULTVIEW=<digit>` as `OPEN_USER` + digit, object IDs as `<NAME>`;
  `wpclsNew` refusing `WPObject` itself and its order (object, title or the class's, lock, `wpSetupOnce`, initialized); `wpclsQueryTitle` defaulting to the class name, `wpclsQueryStyle` to 0, `wpclsQueryDefaultView` to `OPEN_SETTINGS`;
  the save calls keeping their data with the object, a restore of another kind failing, a buffer too small giving FALSE and the size needed; `wpSaveDeferred` saving at once; `wpDelete` without a dialog;
  `wpInitData` / `wpUnInitData` from `somDefaultInit` / `somDestruct` and `wpclsInitData` from `M_WPObject`'s `somDefaultInit`; `somBuildClass` running a metaclass's own `somDefaultInit` on the class object after building it.
- **`WPFolder`** (ADR-0129):
  the `QC_FIRST` / `QC_NEXT` / `QC_LAST` (0, 1, 2) and `FOI_POPULATEDWITHALL` / `FOI_POPULATEDWITHFOLDERS` (1, 2) values; the content list's order (as the objects came) and an object leaving it when deleted or made dormant;
  `wpDeleteContents` deleting the rest after a refusal (`NO_DELETE`); `wpclsNew` naming a new file after its title (`_` for unusable characters; a taken name numbered, see unique names); `wpQueryFolder` returning the folder unlocked;
  `wpclsQueryFolder` locking only when asked; `WPFolder`'s class title "Folder".
- **`WPFileSystem` and its EAs** (ADR-0129):
  the `WARPINE.WPSTATE` EA (a `WPAbstract` record); an initialized object's title change renaming its file (`_` for characters a name cannot hold), `.LONGNAME` only when title and name differ; `wpQueryEASupport` always `NO_ERROR`;
  `wpSetAttr` leaving the dates; `wpclsQueryObjectFromPath`'s class order (the state's class, `WPFolder` for a directory, `WPDataFile`) and objects of the same path in any case being one; `wpQueryRealName`'s buffer rules (NULL gives the size;
  too small:
  FALSE and the size); `wpFree` deleting the file before the object. `DosSetPathInfo` level 2:
  EA names kept as given, `oError` counted from the list's start, the whole list checked before anything is set; `DosQueryPathInfo` level 5 keeping the caller's case and not requiring the file to exist.
- **Workplace objects created through the profile** (ADR-0130, 2026-11-26):
  deferred creation (a record without saved values, the title and setup queued in `WrpWPS:Pending`, the object made by `wpSetupOnce` when a process asks for it);
  the `CO_FAILIFEXISTS` / `CO_REPLACEIFEXISTS` / `CO_UPDATEIFEXISTS` values (0, 1, 2) and an unknown flag failing; the title queued first as `TITLE=`, its trailing carets dropped; a key's last occurrence winning (`wpScanSetupString` too);
  the class checked only when the object is made, and a record whose class the asking process lacks left in place; `WinSetObjectData` reaching an awake object when it is next asked for; the location unused;
  `WinDestroyObject` removing every ID that names the handle.
- **`WPAbstract` and the user profile** (ADR-0129):
  the record format (applications `WrpWPS:Objects`, `WrpWPS:ObjectIDs`, `WrpWPS:Handles`; a record's magic, version, class name and saved values), handles from `0x00020001`; `WPObject`'s own state under class `WPObject`, keys 1–4;
  saving on every change at once, the restore saving nothing; an object ID refused when another stored object has it; `somFree` keeping the record and `wpFree` removing it; awakening only registered classes descending from `WPAbstract`;
  `WinQueryObject` (PMWP 252) giving a handle only while its record exists.
- **`DrgAcceptDroppedFiles`** (2026-12-02):
  the drop messages answered before the window's procedure in a drag and before `WinDefWindowProc`'s owner forwarding; any acceptable item making the window take the drop; `DOR_NODROPOP` for `DO_LINK`; the target name used when the item has one; `DM_DRAGFILECOMPLETE` sent in one chain after the files handled up to a failure, `DM_DRAGERROR` sent at the failure and its answer awaited (2026-12-03):
  FALSE taken as `DME_IGNORECONTINUE`, `DME_REPLACE` copying over the file at the destination, or moving there with that file put back when the move fails, and refused (`ERROR_ACCESS_DENIED`) for a file dropped where it is,
  a new name replacing the target name only, the same file tried at most 16 more times (`MAX_DROP_RETRIES`) and then given up, `DME_IGNOREABORT` posting `DMFL_TARGETFAIL` for the item and every later one;
  `DM_ENDCONVERSATION` posted, also with `DMFL_TARGETSUCCESSFUL`; FALSE without `PMERR_*` for a bad window, `PMERR_INVALID_PARAMETERS` for another default operation; the registration kept until the program changes it.
- **Conversations about dragged files** (ADR-0249 addendum 2027-01-02):
  `DrgDragFiles` with `fSourceRender` naming no source files, so that a target must ask (the page says only that the caller receives a `DM_RENDERFILE` for each file); `hwndSource` the caller's window and `hwndItem` the conversation's;
  the file made by the system where the caller answers FALSE; a file that is being made already not asked for twice; a file that is there already told with `DM_DRAGERROR` and `ERROR_ACCESS_DENIED`; `DM_RENDER` refused before the drop;
  a `DRAGINFO` whose source's window goes after the drop left to the target; `DF_MOVE` of a `DO_DEFAULT` drag from whether the source file is gone; `DME_IGNOREABORT` refusing every later file;
  a file dropped on a folder taking the item's target name, a name with a path refused; the sizes at which a `PRINTDEST` is refused.
- **Printer objects** (Warpine's own): one, in the System folder, opening `C:\SPOOL`; what has a Print item in its menu can be dropped; `DM_DISCARDOBJECT` sent once a drag, for the first item's mechanisms.
- **Message boxes** (2026-12-02):
  `MB_SYSTEMMODAL` keeping the user's input from the process's other windows and, through the desktop server, from other programs while the box is drawn:
  other programs' clicks dropped, keys to the box's program; not for a package's process, ended by the box's end, its frame no longer drawn, its program's disconnection or the user's Ctrl+Alt+Esc (Warpine's own escape, 2026-12-14;
  OS/2 documents none), other programs' captures and held buttons counting for nothing meanwhile;
  the Help button's hook arguments (`HLPM_WINDOW`, `idWindow` as both topic and subtopic, the box's rectangle) and the Help Manager looking `idWindow` up as a field of the active window's subtable.
- **Session titles and start options** (2026-12-02):
  `WinQuerySessionTitle` / `WinQueryTaskTitle` of session 0 as the caller's own switch entry's title and of another id as the entry whose `idSession` it is, `PMERR_INVALID_SESSION_ID` without one, the error code as the non-zero result, `cb` counting the NUL;
  `WinQueryTaskSizePos` giving `swpInitial` until the first frame takes it, else the next frame's default place with `SWP_SIZE | SWP_MOVE` and `HWND_TOP`;
  `WinStartApp`'s options (`WARPINE_STARTAPP`, Warpine's own) applying to the first frame only, `swpInitial` read when `Length` covers it and used when it gives a size, `pszTitle` as the switch-list title only, `SAF_BACKGROUND` as not making the frame active, `SAF_MAXIMIZED` / `SAF_MINIMIZED` as a posted `WM_SYSCOMMAND`;
  `pszIcon` read as an `.ICO` file the first frame takes over its `FCF_ICON` icon, carried in hexadecimal digits in the record;
  a `SAF_STARTCHILDAPP` program killed (not asked to close) at its starter's normal end, and killed too when its starter is killed or ends by a fault (`PR_SET_PDEATHSIG`), its own child applications following it the same way.
- **Menu item messages** (2026-12-02):
  `MM_SETITEMHANDLE` searching the pull-downs; `MM_SETITEM` keeping the item's text and copying a `hwndSubMenu`'s items;
  `MM_SELECTITEM` as the keyboard menu mode (a pull-down row highlighted with its bar item) and its dismiss flag posting with `CMDSRC_MENU`, pointer FALSE;
  `MM_QUERYSELITEMID` the bar item, or with `fIncludeSubmenus` the deepest highlighted row; `MM_QUERYITEMRECT`'s rectangles (bar items from the bar's inset and label widths, the bar `MENU_BAR_HEIGHT` tall;
  a pull-down row below the bar under its item, `MENU_DROPDOWN_W` wide; a pop-up menu's rows from its top; a cascade's rows where Warpine opens it, `cascade_offset`, FALSE in a pop-up menu's cascades);
  a frame's `FID_MENU` taken as a menu bar without `MS_ACTIONBAR`; `MM_SETDEFAULTITEMID` accepting an item anywhere in the menu (one default per menu window;
  `MS_CONDITIONALCASCADE` counted when the menu or one of its pull-down handles has it, ADR-0155), and FALSE without `MS_CONDITIONALCASCADE`;
  a pull-down row whose cascade holds that default choosing it on a click, Enter or its mnemonic (Right and the resting pointer still open the cascade; no click area for the arrow; only cascades of a menu bar's pull-downs);
  the default drawn with the check mark of `MIA_CHECKED` while `MM_QUERYITEMATTR` does not report it (2026-12-03).
- **Breeze icons and pointers** (ADR-0147, 2026-12-03):
  the Breeze icon chosen for each `SPTR_*` (`dialog-*`, `text-plain`, `document-multiple`, `folder`, `application-x-executable`) and the cursor for each system pointer (`default`, `text`, `wait`'s first frame, `size_all`, `size_fdiag` / `size_bdiag` / `size_hor` / `size_ver`, `not-allowed`);
  rendering each at 32 × 32; hot spots rounded down; icons blended source over in sRGB values, without gamma; the wait pointer animated at Breeze's 30 ms;
  mini icons (16 × 16) for places of 16 × 16 or less, the file / several-files / folder / program ones rendered from their 32-pel SVGs.
- **Help files' codepage** (ADR-0132): codepage 850 for a file without an NLS table or naming codepage 0; only the country record read (not the DBCS ranges or the grammar).
- **Formatted help panels** (ADR-0146, 2026-12-03):
  margins counted from column 1 for every margin escape (`:lm margin=1` is none); an example's or `:lines.` block's automatic spacing off and its own line; `:nt.`'s margin the current column until the paragraph ends; one blank line between paragraphs; the right margin, colours, fonts and images read past.
- **Warp 3's default colours** (ADR-0149, 2026-12-03): every value measured from a lossy screenshot of Warp 3 and rounded (`#008080`, `#400080`, `#CCCCCC`, `#808080`); the menu highlight and selection colours Warpine's own.
- **rxSock** (ADR-0153, 2026-12-03):
  a stem without an address giving -1 with `ERRNO` 22; `SockLoadFuncs` printing nothing; `SockGetHostId` as `gethostid()` in network order; the host's resolver for `SockGetHostByAddr`; a waiting call ending with `EINTR` when the program is asked to stop.
- **REXXUTIL's screen, keyboard, EA and INI functions** (ADR-0084):
  a missing EA read as an empty value; `SysCurPos` clamped to the screen; `SysGetKey` giving `''` under RexxStart; deleting a missing key or application answering `'ERROR:'`.
- **REXXUTIL's Workplace Shell functions** (ADR-0084):
  `SysOpenObject`'s view names and its flag's words `TRUE` / `FALSE`; `SysQueryClassList`'s entries as `class module`; another option or flag being Error 40; CMD.EXE starting the Workplace Shell for a script with the shell's environment.
- **CMD.EXE's system and file tools** (2026-12-03):
  the messages of DATE, TIME, VOL, VERIFY and CHCP; ATTRIB's and TREE's output layout; a two-digit year as 1980–2079; CHCP accepting every code page Warpine converts (OS/2 takes the two `CODEPAGE=` prepares);
  XCOPY's messages and `/V`, `/F` accepted without effect;
  XCOPY's `/R`, `/O` and `/T` as the Command Reference's examples word them, its `/P` prompt `path (Y/N)?`, other keys asking again, input that runs out ending XCOPY with return code 3 ("ended by user"), and files copied in name order;
  the verify flag changing nothing.
- **HOSTNAME.EXE and HOST.EXE** (ADR-0152): their output and exit codes.
- **Tools**: the preprocessor's limits of 2^20 tokens per expansion and 64 levels of expression nesting; `os2rc`'s 16 submenu levels.
- **Networking and CMD**:
  `send` / `recv` flags other than `MSG_OOB`, `MSG_PEEK` and `MSG_DONTROUTE` dropped; at most 8 host resolver lookups left running after their callers gave up; a `2>&1` to the screen leaves programs' standard error where the shell's goes;
  without `2>` the shell's error messages go to its standard error, the screen, even when its output is redirected (IBM's CMD.EXE's choice there is not documented).
- **Desktop server limits** (ADR-0156): an 8 MB outbox per client, then disconnection; a 5 s handshake, 16 at once; 256 queued messages per client; 1024 stacked frames per client; 100 ms pause after a failed `accept`.
- **PM limits**:
  at most 1024 timers per process, `NULLHANDLE` timers' ids from 0x8000, timer intervals rounded to the clock tick; 4096 posted messages per queue; an MLE's 16 M characters; embedded dialogs hit-tested 64 deep.
- **Control Program fixes**:
  a read-only handle's lock is a read lock (Linux cannot write-lock it); the default file handle limit 256 and `DosSetMaxFH`'s lower bound (the handles open); at most 1024 open searches; queues are the process's own (`DosOpenQueue`'s pid is this process's); a read-only holder may not give write access.
- **Loader and VIO checks**: VIO N-writes and attributed string writes wrapping to the next row like `VioWrtCellStr`.
- **`DosLocalInfo` / `DosGlobalInfo`** (DOSCALLS 216 / 217, 2026-12-09): their values the selectors `DosGetInfoSeg` gives (from their names; no public description), the local segment built for thread 1.
- **`DOS32TIB`** (DOSCALLS 419, 2026-12-09): its value Warpine's TIB selector 0x1B (OS/2's own differs); `DosQueryProcAddr` for 419 still a call stub.
- **HiDPI's text scale** (ADR-0159): the title and menu bars 20 pels times sp, other chrome unscaled; the scales taken when a program's desktop link opens.
- **HiDPI's host-pixel goldens** (ADR-0159): detail counted as differing neighbours inside a pel cell, per 32-pixel tile, with a tolerance of 8.
- **Export names in another case**: a DLL's export is found by its name as written, and otherwise by the one name that matches in any case; OS/2's own lookup was not checked.
- **HiDPI's one-pel lines at fractional scales** (ADR-0159, review fixes): at most their cell's host pixels thick, so they alternate between `floor(dp)` and `round(dp)` pixels.
- **HiDPI's chrome at the scale** (ADR-0159, step 4): text at its face's size times dp, placed from its top cell; the title's fit and the menu items' places measured in pels; owner-drawn menu items enlarged.
- **HiDPI in the in-process desktop** (ADR-0159): frames drawn on the desktop's grid, the server's on each pixmap's, a pixel apart at fractional scales.
- **HiDPI's VIO text** (ADR-0159, part 4):
  drawn at the next whole scale and reduced by an area average at fractional scales (a cursor's rows alone, with a pel row above and below, when nothing else changed); enlarged at whole scales.
- **HiDPI's system icons** (ADR-0159, step 5):
  one larger size, 64 pels, resampled by an alpha-weighted area average to every scale; used only for a picture drawn whole; halftoned or inverted `WinDrawPointer` drawings and cropped blits keep the enlarged pels.
- **HiDPI's shapes and lines** (ADR-0159): the controls' anti-aliased shapes with their coordinates times dp; solid diagonal lines between the cells' corners with a square brush `round(dp)` wide.
- **HiDPI's server composition** (ADR-0159):
  grids anchored at each pixmap's and the desktop's top-left, copying as many host pixels as both hold where they round apart; the text cursor enlarged over crisp text; a pixmap's pel size taken as round(host / dp).
- **HiDPI's stroked arcs** (ADR-0159): a path with an arc stroked from its exact points, each segment reaching half a pel past its joins; its pels at 1× follow that outline.
- **HiDPI's raster-operation blits** (ADR-0159):
  each host pixel of a blit's cells mixed with its own value; a source's host pixels taken only at whole scales, for an unstretched blit from a window wholly on its surface.
- **HiDPI's host-pixel copy** (ADR-0159):
  two buffers (pels the truth, a copy in host pixels); pels, filled boxes, outlines, solid axis-aligned lines, clears and unrotated text drawn again at the scale, the rest enlarged cell by cell; pels written directly found by a snapshot comparison; a scroll moves the copy only at whole scales.
- **Handlers after a fault in 16-bit code** (ADR-0110): on the faulting thread's own stack seen flat, with GS the flat data and FS the TIB selector.
- **Large stack objects** (ADR-0094):
  only a stack object of zeros (no page in the file, not the entry object) placed in the allocator when it reaches past the program area; a stack reached by a hard-coded address would miss it.
- **REXX `DIRECTORY()`** (2026-12-09): a directory that does not exist leaves the current one; the result as Warpine writes the path (upper-case drive, backslashes), where IBM's example compares it with the name as given.
- **Code tiles** (ADR-0134):
  an executable object's tiles 16-bit code descriptors only where no data object of the module shares them; a DLL's executable objects tile-aligned and rounded to 64 KB; the GDT code tiles kept for 16:16 fixups.
- **Packed pages** (ADR-0176, 2026-12-09):
  overlapping copies of kinds 2 and 3 from one byte back made a byte at a time (2ine; kStuff copies them by words; kind 1's overlaps, byte at a time too, were checked against LIBCn's packed tools);
  a zero count ends iterated and compressed data (kStuff; 2ine reads on); page flag 8 refused;
  `lx-link`'s packer writes no kind 1 record and no copy from fewer than two bytes back, drops trailing zeros and packs in place, leaving the freed space; no program packed by LINK386 or lxlite is among the tests.
- **UCONV's strictness**: `ULS_ILLEGALSEQUENCE` for input not valid in the codepage (Warpine's CP950 decoder:
  a sequence it replaces); `?` as the substitution byte, counted in `*nonidentical`; at most 16 MB per call (`ULS_INVALID` beyond).
- **Menu limits** (ADR-0155): 16 levels, 4096 items per menu window.
- **UCONV's empty name** (2026-12-03): `ULS_INVALID` when the process codepage is one UCONV cannot convert; a UTF-8 process codepage (1208) as `UTF-8`.
- **Text Editor's recent files and encodings** (ADR-0148): four recent files, the profile keys `TextEditor` / `Recent` and `Encoding`, the encodings offered.
- **FIND.EXE, SORT.EXE and MORE.EXE** (ADR-0152):
  FIND's exit codes (0 found, 1 none, 2 error), the blank line before each `---------- NAME` header and the `/C` line with a file name; SORT comparing without case and keeping equal lines in order;
  MORE's prompt text (`--More--`, the Command Reference's), any key going on a whole screenful (the Command Reference's "press any key";
  no other keys), and passing text through without pauses when its output is not the screen.
- **ICMP and PING.EXE** (ADR-0152, 2026-12-03):
  a ping socket standing for a refused raw ICMP socket (only on `EPERM` / `EACCES`); the synthesised IP header's id, TOS, flags (0) and destination (the socket's address, 0.0.0.0 unbound); `PING.EXE`'s options, output and exit codes; `C:\WARPINE\BIN` and the default `PATH=C:\;C:\WARPINE\BIN`.
- **The session's system colours** (ADR-0154, 2026-12-03):
  the desktop server as the table's keeper; a change applied in its program first, then sent; a new program's colours arriving just after its welcome; no persistence between sessions (since ADR-0204:
  saved by System Setup in the profile, applied by the Shell's desktop).
- **The crash box** (ADR-0151, 2026-12-03):
  its wording, buttons and details; shown for CPU exceptions without a handler and for exceptions every handler passed on, but not for `XCPT_SIGNAL`; the ten-minute limit; `WARPINE_CRASH_DIALOG`; the stderr notice of a PM program whose desktop server died and was not followed by another (ADR-0224).
- **Applications on drive C** (ADR-0150, 2026-12-03):
  the `C:\WARPINE\APPS\<NAME>` layout and installing by `make`; an executable outside every drive reporting `C:\NAME.EXE` (and its DLLs `C:\`); the Text Editor's help panels' text, numbers and help table; the help window taking the focus with `WM_SETFOCUS` and the owner's kill-focus notification to the window that had it.
- **System colours of controls and menus** (ADR-0149):
  which `SYSCLR_*` index each part of each built-in control and menu draws in (faces `SYSCLR_BUTTONMIDDLE`, fields `SYSCLR_ENTRYFIELD` also for MLEs, list boxes and check boxes, shafts `SYSCLR_SCROLLBAR`, the background behind controls in a client `SYSCLR_WINDOW`); a table per process rather than for the system.
- **MLE scroll bars and lines** (ADR-0148):
  the scroll bars' ids (`FID_VERTSCROLL` / `FID_HORZSCROLL`) and width (the frame's); a horizontal line step of 8 pels and pages of the view's width; the view following the caret only when the selection or text changed;
  the whole view scrolling sideways by pels; the last line scrolling to the top without `MLS_LIMITVSCROLL`; `MLN_VSCROLL` / `MLN_HSCROLL` only for scrolls the caret did not cause; `MLM_CHARFROMLINE` past the last line answering the last;
  `MLM_QUERYLINELENGTH` counting the whole line with its break; lines counted as rows shown; the 1 MB limit of a window text.
- **MLE text messages** (ADR-0148, 2026-12-03):
  one level of undo with a typed run as one step and undo again as redo; no default text limit; `WinSetWindowText` leaving the changed flag alone; insertion points counted in characters; `MLN_CHANGE` posted, not sent.
- **Workplace Shell associations** (ADR-0129):
  `WPDataFile`'s default view `OPEN_RUNNING`, a file without an associated program opening its Settings notebook;
  `wpQueryAssociatedProgram` searching the stored program objects by type before name filter, the lowest handle first, filters comma-separated with `*` / `?` and no case, the system default type "Plain Text", the program returned unlocked;
  the Open as submenu after Open, its IDs and order, and Open itself staying the default view rather than a conditional cascade.
- **Workplace Shell Help submenu** (ADR-0129):
  the `WPMENUID_HELPINDEX`, `WPMENUID_EXTENDEDHELP`, `WPMENUID_HELPKEYS` and `WPMENUID_HELP_FOR_HELP` values (the Reference names them, without values); Help as a conditional cascade with General help its default; no Using help or Keys help items (no panels for them).
- **Workplace Shell drag and drop** (ADR-0129):
  `wpFormatDragItem`'s type `Unknown`, its RMF `<DRM_OBJECT,DRF_OBJECT>` (a file adding `<DRM_OS2FILE,DRF_UNKNOWN>`, its directory with a trailing backslash the container name), `ulItemID` the object's drag record and `DO_MOVEABLE` / `DO_COPYABLE` from the style;
  `WPObject`'s `wpDragOver` `DOR_NEVERDROP` and `wpDrop` `RC_DROP_ERROR`, `wpDraggedOverObject` / `wpDroppedOnObject` FALSE;
  a folder taking `DRM_OBJECT` items whose source window is in its own process and `DRM_OS2FILE` items of any source through `wpclsQueryObjectFromPath` of their container and source names (2026-12-03), `DO_DEFAULT` as a move, `DOR_NODROP` for itself and `DOR_NODROPOP` for an operation other than move, copy and link or one the item's style refuses;
  `wpDrop` returning `RC_DROP_ITEMCOMPLETE`, the result shown at `wpQueryNextIconPos` only in a view of the folder (a tree view only for folders), a moved record taken out of the item's `hwndItem`;
  a view dragging the selection when the dragged record is selected, else that record (2026-12-03), with the dragged record's icon, the drop point mapped from `DRAGINFO.xDrop` / `yDrop` into the container, the next icon position cleared after the drop, the DRAGINFO freed by the view after a drop.
  A program object taking only file system objects (`DOR_DROP` with `DO_UNKNOWN`), starting one copy per dropped file with its name in place of `%*` (else after the parameters, a space between), quoted when it holds a space; a shadow passing drags and drops to its object (2026-12-03).
- **Help tables and F1** (ADR-0143):
  the help-table entry chosen by the active window's id (`HM_SET_ACTIVE_WINDOW`'s, else the associated window's) for every help mode, the subtable item by the focus window's id (the menu item's for `HLPM_MENU`);
  `HM_HELPSUBITEM_NOT_FOUND`'s mp1 the `HLPM_*` value as a USHORT and mp2 `MAKELONG(topic, field)`; `HM_ERROR` sent for a missing table, entry or bad subtable and for a panel not found, its answers unused;
  `HM_EXT_HELP` answering 0 after `HM_EXT_HELP_UNDEFINED` and `HMERR_HELPITEM_NOT_FOUND` / `HMERR_HELPTABLE_UNDEFINE` when it has no entry; `HM_KEYS_HELP` without an active window `HMERR_HELPITEM_NOT_FOUND`;
  the contents as the first library's visible headings indented two spaces a level, titled "Contents";
  `HM_HELP_INDEX` showing the first library with index entries as plain text titled "Index" (in the file's order, `:i2.` entries indented two spaces, each followed by " - " and its panel's title unless that equals the entry, ignoring case), `HMERR_INDEX_NOT_FOUND` when no library has one;
  a NULL subtable as an empty one; the table bounds (16,000 entries, 64 KB subtables) applied as reading limits; `WinCreateStdWindow`'s frame id from `idResources`' low word.
- **The SOM Interface Repository** (ADR-0145, 2026-12-02): the IR file format (`.ir`, `WRPIR\x1a`, version 1:
  records and a string table) and its limits (16 files of 16 MB, TypeCodes 32 deep); the right-most file's definition winning; a new object for every lookup;
  `somInterfaceRepository` making a `Repository` only once the program has made the class; RepositoryIds as `::Module::Name` and a parameter's as its operation's plus `::name`; each attribute's `_get_` / `_set_` as `OperationDef`s;
  included files' definitions written, a redefined interface dropping the members it lost, undeclared names as `tk_foreign` of size 0;
  the description structures and `Identifier`, `RepositoryId`, `ContextIdentifier`, `somModifier`, `InterfaceName` at file level, the descriptions' `mode` fields as `unsigned long`;
  `Description.value._type` a `tk_foreign` TypeCode named after the structure; `describe_interface` including inherited operations and the accessors;
  an operation's description and `describe_interface` taking parts from objects kept until `release_cache`, which frees only those; `lookup_modifier` returning "" for a modifier without a value;
  `Contained`'s own `describe` returning an empty description; `WrpTypeCodeNewV` at SOM 3121; `somidl`'s `-u` adding the `ir` emitter, `-p` defining `__PRIVATE__`, `SOMIR` split on `;` only;
  `dllname` read through the repository's own `lookup_modifier` method with the id `::` + the class name, from the repository set or else a `Repository` the kernel makes and keeps (never handed out), only when the program has made the class;
  an empty value taken as none; `somFindClass` consulting it only when no file is given and the program's `SOMClassInitFuncName` is the default;
  the library's name `SOMIR.DLL` and its exports (the eleven `NewClass` procedures, no `SOMInitModule`), the classes' `dllname` `somir.dll`, and `somInterfaceRepository` loading `Repository` from it when the program has not made the class.
- **SOM TypeCodes** (ADR-0128, 2026-11-25):
  the guest block's layout (kind, count, a word per parameter, the strings); `TypeCodeNew` taking the TypeCodes it is given, copying one already held or given twice, sharing constants, and `TypeCode_free` of a held TypeCode doing nothing;
  an unknown TypeCode as `tk_null` with size, alignment and parameter count 0, unequal to everything, printed `NULL`; the limits (32 deep, 1,024 members, 4,096-byte strings, 65,536 per process);
  `double` aligned to 4 and a foreign type aligned by its size; `TypeCode_setAlignment` taking a power of two up to 64 and changing only the alignment; the union flags kept apart from the `3N+2` parameters;
  the exception `::TypeCode::Bounds` without a value; `TypeCode_print`'s spacing and newline; `TC_Object` as an object reference to `::SOMObject`; the `TC_*` constants as calls of `WrpTypeCodeConstant` (IBM's are data);
  `WrpTypeCode_parameter` under the SDK's inline `TypeCode_parameter`; the ordinals 3109–3120.
- **SOM class manager's registry** (2026-11-25):
  the ordinals 3410–3414; `somSubstituteClass`'s error codes (`SOMERROR_NotRegistered`, `SOMERROR_NoParentClass`, `SOMERROR_BadArgument`;
  the Reference says only "non-zero"), that it points the original's `ClassData.classObject` at the new class (how `<orig>New()` comes to make the new class), and that a class unregistered drops its substitution;
  `somMergeInto` copying nothing (the registry is the kernel's) and leaving the old receiver working rather than delegating to the target, ignoring a target that is no class manager;
  `_get_somRegisteredClasses` in no particular order (by class object address).
- **SOM entries added after the Reference** (ADR-0072):
  their ordinals (3100–3101, 3222–3223, 3328–3337, 3408); `somCastObj` by the ancestor's method table, no derived class; `somGetMethodData`'s type 0 and descriptor 0; `somGetMethodDescriptor` 0; `somGetMethodIndex` -1 for none; `somEnvironmentEnd` doing nothing; the `SOM_WarnMsg` text.
- **SOM corrections after the Reference** (ADR-0062):
  `SOMERROR_NotRegistered` (20159) from `somUnloadClassFile` of an unregistered class; a class no file made freed alone with 0; the root classes refused; "Test passed:
  …" / "Assertion passed:
  …" as the noted text; `SOMERROR_OutOfMemory` (20099) for allocation failures; the class manager's methods called only for a class not registered.
- **SOM class loading and data resolution** (ADR-0060, ADR-0062):
  - `SOMERROR_BadArgument` (20199) as `somDataResolve`'s error for an object without the token's data; `somDataResolveChk` at ordinal 3079;
  - `ERROR_PROC_NOT_FOUND` from the default `SOMLoadModule` for a DLL with neither entry point, the DLL staying loaded;
  - an empty or unreadable name from a replaced `SOMClassInitFuncName` falling back to "SOMInitModule".
- **`somBuildClass`** (ADR-0073):
  `inheritVars` unused;
  `mt`'s action codes for dynamic (1) and nonstatic (2) methods, a nonstatic method's override refused with a warning and no error, a method of an inherited nonstatic one's name reintroducing it (a new token, found first by name in the class that reintroduced it), a dynamic method's `ClassData` entry left alone;
  scoped override names by their last part; `imt` parents from 1; only the first parent's metaclass considered; the field data token's form; `dataAlignment` / `somDynamicSCI` unused; the class init function called last.
- **`somidl` and its protocol** (ADR-0122):
  - the control-block structures (`somInitCtrl`, `somDestructCtrl`, `somAssignCtrl`), their per-class table, and the macro names beyond those the SOM Programming Guide shows;
  - the exact text and formatting of generated files, the implementation template's contents and the `def` emitter's output;
  - which SOM IDL modifiers are accepted, ignored or refused at each stage;
  - `__SOMIDL__` and any other predefined macros;
  - `--dump`'s format, the nesting limit (32), constants resolved by the last part of a scoped name, and the implementation section read by shape;
  - the shared preprocessor's 16 MB limit on the text one run reads;
  - `WrpSomDataExport` (SOM 3090) and the data exports as macros over it; `WrpSomInitCtrlNew` / `WrpSomInitCtrlFree` / `WrpSomInitWalk` / `WrpSomDestructWalk` (3091–3094);
  - the table's order (post-order, parents left to right), and the hand-over of an inherited initializer or destructor to the kernel's walk;
  - the root IDL's signatures for methods the Reference does not document (marked private), `somtypes.idl`, and `somParentMtabStruct` declared only up to `instanceSize`;
  - the C bindings' text:
    the names of the static data (`somMN_`, `somSCI_` …), `<Class>_parent_<method>` beside the Guide's `<Class>_parent_<Parent>_<method>`, `SOMGD_<method>` guarding the short forms, interface-level names prefixed with the class, enums from 1,
    `in` structs passed by value, an empty `<Class>Data` for a class without instance variables, a layout-1 `somStaticClassInfo`, the root classes' `NewClass` called with 0.0, and the `def` emitter's one-name-per-line output;
  - stage S4:
    the exception calls at SOM 3096–3099 and the `Environment`'s first three words as `_major`, name, value; the exception name kept as given (not copied); a value not from `SOMMalloc` left alone by `somExceptionFree`; `somEmpty_` in an exception without members; union labels kept only as comments; `TypeCode` opaque;
  - stage S3:
    the C++ class deriving from the first parent only, with later parents' methods forwarded; `init` methods as C++ constructors; `directinitclasses` as a string of names or one name, passed by `WrpSomSetDirectInitClasses` (SOM 3095); `SOMObject`'s copy and assign initializers as a shallow copy of the whole instance (SOM 3214–3221);
  - the C++ bindings' shape (no `_method` macros or `<Class>New()` in `.xh`; methods inline with `this`);
  - module-scoped SOM class names as "Module::Interface", interface-level types named `<Class>_<name>`, attribute accessors' parameter named after the attribute, and the accessors the bindings implement (a plain assignment and return, no copying of strings or sequences).
- **SOM layouts** (ADR-0072):
  - the Toolkit 4.5 copy (`bitwiseworks/os2tk45`) the layouts rest on, not checked against an IBM distribution;
  - lacking root methods raising 20171 (the Ignore severity) instead of IBM's fatal `SOMERROR_NotImplementedYet` (20179);
  - `somParentMtabStruct` fields after the instance size left 0, parents counted from 1;
  - a class without a version accepting any; `somTestCls`'s error code; the text of a kept `somAssert`; `somCheckArgs`'s levels;
  - `dataAlignment` 4, `classInfo` and the protected data 0.

- **The SDK and its tools** (ADR-0101–0104):
  - `DosGetMessage` (ADR-0105): Warpine's own message format and bound segment (IBM `MKMSGF` files not read), bound messages first, ids for `E` / `W` only, the fall-back texts, no codepage conversion (so never `ERROR_CODE_PAGE_MISMATCHED`);
    `DosPutMessage` leaves a word longer than a line whole and breaks Chinese and Japanese between characters; `DosQueryMessageCP` without room `ERROR_BUFFER_OVERFLOW`;
  - layouts taken from Open Watcom's headers where IBM's references give no sizes;
  - `lx-link`'s export ordinals;
  - one C++ runtime per module, and C++ exceptions apart from OS/2's exception dispatch; across modules (ADR-0107):
    the `WARPINE` unwind-table calls, tables found through the module holding the PC, the shared runtime block at `TLM_PAGE + 0x800` with one C++ runtime layout per process;
  - the GDB stub's library list: companions only beside the DLL's file, host paths sent, the first stop at Warpine's start thunk when DLLs have `_DLL_InitTerm`.
- **Language and region** (ADR-0233, `settings/locale_names.rs`, `loader/locale_formats.rs`, `loader/locale.rs`):
  which aspects a language and a region fill, and the order of their sources; the territory each country code stands for, the first where several share one;
  the formats from the Unicode CLDR 49.1, where IBM's own values are not public, what `COUNTRYINFO` cannot hold of them (a two-character separator, a month's name, the half of the day before the time) simplified, and `-` kept in the United States' dates;
  `WinStartApp` renewing `LANG` and `LC_…`; the ISO 4217 code where a code page lacks the currency's sign; the code page of each language.
- **LIBUNI** (ADR-0234, 0235, `uls/`, `loader/libuni.rs`):
  - locales:
    the form of a token and of the name of all categories; the category each item follows; `UNIV`'s values; the items that are empty or 0; numbers read as Windows has them (paper, first week, negative amounts); the texts of the Unicode CLDR 49.1, where Warp's locale files had their own; days and months named as they stand alone, not as inside a date; the form of `UniQueryLocaleList`'s list;
  - characters: which have an attribute IBM only names, and the numbers `UniQueryAttr` gives; the value of characters that are no digits (`UniQueryNumericValue`); the three Japanese transforms;
  - dates: POSIX's conversions beside IBM's; `?` for a name out of range; `%Z` from `TZ`; `UniStrptime`'s two-digit years (1969 to 2068), the days of the week and of the year it works out, and its refusal of a day the year does not have;
  - numbers and money: success and 0 where there is no number; `ULS_RANGE` for one that becomes 0; -1 for an amount that does not fit; `UniStrfmon`'s details as in POSIX's `strfmon`;
  - sorting: CLDR's order, not Warp's tables; two bytes of ICU's sort key to a character of `UniStrxfrm`'s; 0 for texts that cannot be read;
  - calls: `UniTransformStr`'s sizes for a string to its NUL and at a full buffer; a failure's value where OS/2 would end the program; names of languages and countries in the reader's own Chinese characters.
- **CONFIG.SYS**:
  the `THREADS=` lower bound (64; IBM's Command Reference confirms the maximum 4095 and the default 64 but gives no lower bound; older sources give 32), clamping a value outside the range, duplicates and comments; for `LIBPATH` and `SET`, see ADR-0092 (the program's own directory searched, a read per process, the `SET` name and value rules, Warpine's base environment).
- **A page of its own per PDPT** (ADR-0131):
  each thread's PDPT has its own 4 KB page in `PDPT_AREA_BASE`, as nested AMD hosts appear to need a PDPT in a page no other paging structure shares and nothing writes; the cause on GitHub's AMD runners is inferred from three placements, not documented.
- **TLB shootdown timeout** (ADR-0114): a shootdown waits at most 2 s for the vCPUs, then goes on with a warning; the bound is Warpine's own.
- **`MIA_NODISMISS`**:
  the PM Reference says the item does not dismiss the menu when selected; Warpine keeps menu mode and the open pull-down, sends `WM_MENUSELECT(TRUE)` and the command, and no `WM_MENUEND` until menu mode ends another way.
- **`WinDefDlgProc` and a dialog's menu**:
  it takes `WM_UPDATEFRAME(FCF_MENU)` as `WinDefWindowProc` does for a standard frame, passes button-1 presses and pointer moves to the menu bar, starts keyboard menu mode for `SC_APPMENU`, and returns TRUE for `WM_MENUSELECT`; the PM Reference describes the technique of giving a dialog a menu but not each default.
- **A click on a minimized frame**: opens its system menu when released without a drag (the press still starts a drag); a double click restores the frame even though the menu its first click opened may lie over it.
- **`somDispatchD` failing** (ADR-0126): returns 0.0 when `somDispatch` finds no method it can apply; the descriptor is not used.
- **Dynamic methods** (ADR-0126):
  added at any time, ready or not; added again, replaced; a name the class has as a static method, a NULL procedure or more than `MAX_METHODS` per class not added; without an apply stub, found but not dispatched; parents searched left to right, depth first.
- **`MAXWAIT=`**: clamping a value outside 1–255 (the range and the default of 3 seconds are the Command Reference's); reported by `QSV_MAX_WAIT` only.
- **Redirected standard input is not echoed**:
  `DosRead` of a piped or redirected handle 0 returns the data as is (echo and editing belong to the keyboard in cooked mode).
  Whether OS/2's CMD shows commands it reads from a pipe is not described (the Command Reference's CMD panel says nothing of redirected input); Warpine's CMD does not.
- **ANSI keyboard reassignment** (`ansi.rs`, `console.rs`): the key codes as ANSI.SYS's (a number, a quoted character, `0;n` / `224;n`), an empty string giving the key back, at most 256 keys, the string typed with scan code 0.
- **IBM DBCS code pages 942, 943, 1381, 1386** (`codepage.rs`, `locale.rs`):
  decoded as Shift-JIS (942, 943) and GBK (1381, 1386) through `encoding_rs`; their lead-byte ranges from ICU's `ibm-942_P12A-1999`, `ibm-943_P15A-2003`, `ibm-1381_P110-1999` and `ibm-1386_P100-2001` tables; IBM's user-defined and vendor characters not distinguished.
- **CP950** (`codepage.rs`):
  OS/2's CP950 taken as Big5 with the ETEN extensions (`encoding_rs`'s C6A1–C7FC, F9FE and A3C0–A3E0 kept) and without HKSCS; its user-defined areas mapped to private use in Windows' EUDC layout.
  No public table of OS/2's own CP950 was at hand.
- **`KbdStringIn` line editing** (`kbd_line.rs`):
  the editing keys (the reference names none) as DOS's — F1 / → one template character, F3 the rest, Del skipping a template character, Ins toggling insertion (off again at the line's start or after Esc), Esc cancelling the line, Backspace moving back in the template too; other extended keys dropped in ASCII mode.
- **Palette, blink and code page on the text screen** (ADR-0012):
  palette register values read as EGA `rgbRGB`; text blinking in the cursor's phase; `DosSetProcessCp` as well as `VioSetCp` showing the screen's bytes again in the new code page; the overscan colour kept and reported but not shown; `VioPrtSc` refused with `ERROR_VIO_SMG_ONLY` (the reference names that error but says only that programs "may not issue" it).
- **Advanced VIO** (`avio.rs`):
  only the VGA-compatible format (0) with one attribute byte; cells of 8 × 16 pels whatever `VioSetDeviceCellSize` asks;
  `VioSetOrg` / `VioGetOrg` (no reference page) as the space's cell drawn at the window's top-left, a row or column past the space `ERROR_VIO_ROW` / `ERROR_VIO_COL`; a VIO call's handle that names no space works on the screen;
  an associated space redrawn after each VIO call that writes its cells, only the block of cells changed since it last drew (whole after `VioAssociate`, `VioSetOrg` and `VioShowPS`);
  `VioSetMode`, `VioGetBuf`, `VioShowBuf`, `VioSetFont`, `VioSetState`, `VioSetCp` and `VioSetAnsi` refuse a space's handle with `ERROR_VIO_INVALID_HANDLE` and `VioSetCurType` ignores one (they would change the screen;
  code review of round eight group C); a space whose window was destroyed no longer associated; the attribute's colours from the CGA palette, its high bit a bright background; a DC that is no window's `ERROR_VIO_INVALID_PARMS`;
  at most 64 spaces a process; no cursor drawn.
- **`VioGetFont` / `VioSetFont`** (ADR-0012):
  the current font and `VioSetFont` of the screen's cells only, another size `ERROR_VIO_FONT`;
  the screen's cells 8 × 16 up to 30 rows, 8 × 14 up to 34, 8 × 8 beyond (the tallest whose rows fit VGA's 480 scan lines), or the height a `VioSetMode` record of 12 bytes or more names by `vres / row` (8, 14 or 16), DBCS code pages always 8 × 16, the ANSI display modes 8 × 16;
  a mode change to cells of another height dropping the program's font; the VIO window drawing in the screen's cells unless the user chose a Font Size;
  ROM fonts of 8 × 8 and 8 × 14 cells from unscii-8 and Terminus Font, whose look is not IBM's, a character they lack Unifont's reduced (each row the OR of those it covers);
  `cbData` below the font's size `ERROR_VIO_INVALID_LENGTH`; a `VioGetFont` `pbData` of 0 reporting the size only; the ROM font's DBCS lead bytes blank;
  a program's font drawing single-byte characters only and lasting across code-page changes.
- **DBCS on the text screen** (ADR-0012):
  an 8 × 16 glyph centred in a DBCS character's double cell; a lead byte without its trail byte (control byte, escape sequence, last column) shown alone as `�`; a TTY lead byte at the end of one write paired with the next write's first byte.
- **Extended keys** (`key_codes.rs`): a shifted cursor or editing key keeps its plain scan code (with the shift state); the window's keys have character 0x00, never 0xE0.
- **Text programs on streams** (ADR-0221, Warpine's own):
  what chooses them; VIO cell writes not reaching standard output; the host's line mode at a terminal, its line ends CR LF for `DosRead` and Enter for a key; a child's output in its codepage, the host's in UTF-8.
- **16-bit VIO / KBD / MOU** (`far16_sub.rs`):
  a 16-bit call doing exactly what Warpine's 32-bit VIO / KBD / MOU code does for the same call (OS/2's 32-bit programs reached the same 16-bit APIs through thunks, so the structures agree; the behaviour is Warpine's reading).
- **Far16 calls** (ADR-0134):
  the 16-bit thunk tile at `0x00F00000` in 32-bit processes too, given up (calls skipped, returning 0) when the program's objects cover it; GDT code tiles for 16-bit code in executable objects (the first 128 MB).
- **SDK runtime and somidl**:
  aligned `operator new` throws `std::bad_alloc` for an alignment that is not a power of two; `wpFree` closes the object's views and folder pickers first but does not end a WPProgram's running programs;
  the IR store refuses a whole file if a record's `id` equals its `defined_in`, and `lookup_name` searches nested containers at most 32 deep, each once per lookup;
  `sin`, `cos` and `tan` reduce |x| ≥ 2^63 with the x87's 2π (in range, not correctly rounded), and an infinite argument gives NaN with `EDOM`; somidl refuses a `functionprefix` that is not a C identifier (empty:
  none) and a `filestem` outside `[A-Za-z0-9_]`, and writes string constants with octal escapes (`?` as `\?`).
- **A package's host files and network** (ADR-0165):
  its devices (`/dev/kvm`, `null`, `zero`, `full`, `random`, `urandom`, `tty`;
  `/dev/snd` and `/dev/shm` with `sound`, `/dev/dri` and `/dev/shm` for `WARPINE_DESKTOP=local`) and of `/run` only the resolver's file, checked by the integration tests on SDL's dummy drivers only, not yet on a real desktop;
  `network = "none"` an `AF_UNIX` allow list, `client` refusing `AF_VSOCK`; a `read` or `write` grant of `C:\WARPINE` or a folder in it refused at build and at load.
- **`--gdb`'s client** (ADR-0104): accepted only from a socket of the same user, found in `/proc/net/tcp` (as a Unix socket of mode 0600 would allow); it may change EFLAGS's CF PF AF ZF SF TF DF OF AC only.
- **The bus broker's bounds** (ADR-0166):
  an unanswered call forgotten after 70 s (`MAX_CALL_WAIT` 60 s + 10 s); a body checked in at most 8 × `MAX_BODY` steps; 4096 events queued before readers wait; a package's signals on `org.warpine.*` dropped.
- **The Rust guest crates' generated bindings** (ADR-0015):
  integer constants typed `ULONG` (negative ones `LONG`, but `INT_MIN`, a flag word's top bit, `0x80000000`) unless the macro casts to a header type; bitfields as units of the structure's alignment with accessors; a structure with an alignment of its own `align(N)` rather than `packed`; `NULL` left out; the Pascal calls' imports kept as `_os2p_<Name>` behind wrappers in the documented order.
- **The C runtime's float and long double math** (ADR-0100):
  `float` functions computed in `double` and rounded (correctly rounded but in rare double-rounding cases); `long double` functions to about 19 digits on the x87; `FP_ILOGB0` and `FP_ILOGBNAN` both `INT_MIN` (as glibc on x86), `ilogb(±inf)` `INT_MAX`; `lrint` / `lround` of a value past `long`'s range left as the conversion gives it (no `FE_INVALID`).
- **`DosFlagProcess` to another process** (2026-12-11): `FLGP_SUBTREE` flags only the named process, as `FLGP_PID` does; a flag reaching a 32-bit program is ignored; a flag raised again before thread 1 takes it keeps the newest argument.
- **`strtof` / `strtold`, `<wchar.h>`** (ADR-0100 addendum (2), 2026-12-11): when the heap cannot give their 10 KB of big integers they set `ENOMEM` and read nothing; `mbstate_t`'s layout (no conversion uses it yet).
- **`ci/check_desktop.sh`'s blank-window verdict** (`CHECK_SHOTS=1`, 2026-12-11):
  a confined window counts as blank when the open one has more than 8 colours and it has at most 4, or under a twentieth of them; screenshots at 3.5 s (2 s for `vio-window`) after the start, of the active window.
- **C99's last math functions and `<fenv.h>`** (ADR-0100 addendum (3), 2026-12-11):
  `remquo`'s quotient 0 where glibc gives −8 (a negative multiple of 8); `lgamma` within 4 ulps but next to its negative zeros (122 ulps at x ≈ −2.75); `nan()` ignores its string; `feraiseexcept` sets flags without trapping; `<fenv.h>`'s encodings the x87's (as glibc's x86 headers).
- **Control Program soundness rules** (ADR-0193 and its 2026-12-12 addendum, Warpine's own):
  `ERROR_INVALID_ADDRESS` for `DosFreeMem` and `DosSetMem` given a Warpine block, `ERROR_INVALID_PARAMETER` for `DosSubSetMem`;
  a module's objects and segments and threads' stacks left the program's to change but not to free; a second `DosFreeMem` of a block being freed refused; round-robin shared semaphore slots;
  `ERROR_INVALID_PARAMETER` for an unwritable output pointer where the Reference lists no more specific code.
- **Workplace objects' serials** (ADR-0191, Warpine's own): one serial per live object of the process, never reused before it wraps at 2^32; kept for pop-up menus and the Trash Bin's confirmation.
- **Drag records** (ADR-0191):
  `ulItemID` leads to the object through `OBJECT_FROM_PREC`, as the Workplace Shell Programming Guide says; Warpine's own:
  a record of its own for each object, not a container's (its `MINIRECORDCORE` is empty but for `cb`), and used again for another object once more than 1024 dragged objects went after its own.
- **An asynchronous I/O queue's shared event semaphore** (ADR-0185): posted after the queue's lock is let go (a private one under it), so its post count may trail a completion just taken.
- **Bounded waits for the shared semaphore segment lock** (ADR-0193): at most 10 s, no `SharedState` lock held; running out gives `ERROR_TIMEOUT` to a call with a timeout, `ERROR_SEM_BUSY` to one without.
- **A WE program's message parameter past 32 bits that a call cannot carry** (ADR-0188):
  `WinSendMsg`, `WinPostMsg`, `WinDispatchMsg`, `WinDefWindowProc`, `WinDefDlgProc`, `WinSendDlgItemMsg` and `WinBroadcastMsg` fail with `PMERR_PARAMETER_OUT_OF_RANGE` recorded.
  WE is Warpine's own platform; the code is Warpine's choice.
  Since ADR-0188 addendum 5 a send to another thread's window and a broadcast within the program carry them whole; a broadcast reaching other programs, or a send hook, still refuses them, and a broadcast's built-in targets get a wide value that is no pointer as its low half.
- **Window shadows** (ADR-0195): OS/2 drew none.
  Their blur (a Gaussian of 6 pels' deviation, reaching 18), offset (2 right, 4 down) and darkness (0x48 of 255) are Warpine's own, as are the windows that cast none (maximized and minimized frames and the desktop; the Task Bar casts one since the addendum of 2026-12-17).
- **Waiting for another thread's Workplace object** (ADR-0191): a thread finding a file's or abstract object still being restored by another waits for it in 1 ms steps for at most 2 s, then gives up (no object).
- **How long an unread click of a program once found stalled holds up other programs' input** (ADR-0160): 1 s (`ORDER_HOLD`), then the others' input goes on.
- **One child at a time gets a window's keys** (ADR-0014): a child started while another holds them reads the host's input; OS/2 shares a session's keyboard among its readers.
- **Host menu entries** (ADR-0196):
  their file names (`warpine-*`), the 32-pel icons in the `hicolor` theme, the `Utility` category and the 256-package bound are Warpine's own; for plain programs:
  the `.EXE`s directly inside a folder of `C:\WARPINE\APPS` only, their ids `exe-<folder>-<stem>`, at most 256 programs, files over 64 MB skipped, the icon the lowest-id `RT_POINTER` resource at 32 pels (the picture shown, else a 32-pel entry of its bitmap array), resources over 1 MB not read.
- **Pictures at a display scale, the rest of step 5** (ADR-0159):
  a bitmap array's larger entry taken for the scale (the smallest at least 32 × dp pels wide, else the largest);
  `DP_MINI` drawing a mini icon's own pels at every scale, and the picture reduced to 16 pels (its longer side) for a pointer without one; `WinCreatePointerIndirect`'s mini hot spot scaled from the pointer's;
  memory bitmaps' host copies bounded to 32 M host pixels a process; stretched sources mapped by nearest host pixel.
- **The mouse pointer at a display scale** (ADR-0159):
  as large as its pels, in the display's pixels where it has more than the window's points; from a 64-pel render of the system pointers, reduced by means; a blit's source rectangle of more than 2^26 host pixels a side drawn from the pels.
- **`wpFree` of an object another thread holds** (ADR-0191):
  it waits 2 s in 1-ms steps for other threads' locks, then is refused (FALSE); sixteen lock-holder slots an object; a lock given back by a thread that holds none is taken off no thread's count, and other threads' locks are counted as at least the locks held but the caller's own.
- **Errors for unwritable outputs** (ADR-0193):
  `RXSHV_BADF` from `RexxVariablePool`, `RXQUEUE_STORAGE` from `RexxCreateQueue`, `MCIERR_INVALID_BUFFER` from `mciSendString` / `MCI_OPEN`, `SOCEFAULT` from the socket calls, each subsystem's invalid-parameter code (`ERROR_KBD_PARAMETER`, `ERROR_VIO_INVALID_PARMS`, `ERROR_MOUSE_INV_PARMS`), and `WinUpper` returning 0 for a string it cannot write.
- **Workplace menus, round five** (ADR-0129):
  Using help and Keys help as panels 300 and 310 of Warpine's own `WPHELP.HLP` (shown with `HM_DISPLAY_HELP`, whatever the object's help library, rather than the active window's `HM_KEYS_HELP`); the panels' text;
  Arrange as a conditional cascade of Standard, Grid and Selected only with Warpine's own ids `0x4E03` / `0x4E04` and its row at `WPMENUID_ARRANGE + 0x100`;
  the Selected pull-down's Copy, Move and Create shadow asking one folder for every selected object (at most 256), the name field only for one object, objects done leaving a picker whose OK failed for some; the picker's roots:
  every drive of `DosQueryCurrentDisk`'s map that can be read, the current one selected.
- **Echo of relayed keys** (ADR-0014):
  a child reading its parent window's keys with `DosRead` echoes them into its output only when that output is shown in the window; into a pipe, a file or the host it echoes nothing (OS/2 echoes to the screen).
- **A subclassed frame's own tracking** (ADR-0089, phase 2):
  `WM_TRACKFRAME` posted to the frame (the PM Reference has the frame send it to itself from its title bar or border); the frame moved and sized live while it is tracked (OS/2 drags an outline);
  `WinDefWindowProc`'s `WM_QUERYTRACKINFO` answer (the frame's border width, an 8-pel keyboard step, the frame's rectangle, the desktop as the boundary with `TF_PARTINBOUNDARY` for a move, a 32-pel smallest frame, the desktop's size as the largest);
  a release before the tracking holds the pointer leaving it to the next release; a keyboard move or size not sending `WM_TRACKFRAME`.
- **Files inside a `.WAP` and file icons** (ADR-0170):
  four package views at most, each package at most 256 MB; a view kept while the file's device, inode, size and modification time hold; `WinLoadFileIcon` always a private copy, the icon library's `folder`, `application-x-executable` and `text-x-generic` for the kinds without icons of their own, a program known by its extension; `PMERR_RESOURCE_NOT_FOUND` for a file not there.
- **The desktop following the session, menus below the Task Bar** (ADR-0190 / ADR-0192 addenda 2026-12-13):
  a pop-up menu window's size taken as Warpine draws it; desktop icons from saved positions moved below the view's top by a 48-pel cell; the desktop frame keeping its top strip when the session is resized.
- **Inline preedit** (ADR-0197):
  the composition drawn in the system font on white with a one-pel underline, the selected segment two pels, the cursor a one-pel bar, no shadow; at most 256 characters (1024 bytes on the desktop protocol); given up on commit, on an empty composition and when the focus moves to another window.
- **`--gdb`'s TCP port on request** (ADR-0102): the variable's name `WARPINE_GDB_TCP` and its value `1`; a port refused without it, with no lookup of the peer's process.
- **Package views' bounds** (ADR-0170, code review round five):
  a package's open files hold at most 256 MB inflated (each entry once); at most 4 packages, 64 MB together, kept for looks with no handle on them (the newest always kept).
- **Relayed keys passed through** (ADR-0014): a child sharing this process's own key records echoes nothing when its output is not this process's console or this process echoes nothing itself.
- **A subclassed frame's keyboard size** (ADR-0089): `SC_SIZE` asks `WM_TRACKFRAME` for the bottom-right corner (`TF_RIGHT | TF_BOTTOM`, with `TF_SETPOINTERPOS`); the PM Reference does not say which edges.
- **Guest ASLR's range** (ADR-0125): `WARPINE_ASLR=1` slides the allocator's start by up to 16 MB in steps of a page (4096 starts, 12 bits), leaving 104 MB for a program.
- **The horizontal wheel**:
  PM documents no horizontal wheel; a tilt is `WM_HSCROLL` `SB_LINERIGHT` (right, SDL3's positive) / `SB_LINELEFT`, `WHEEL_LINES` (3) a notch as the vertical wheel's, to the same window, after the turn when an event carries both.
- **`WrpLoadModuleIcon` and listings inside a `.WAP`** (ADR-0170):
  the icon read from the module's file without loading it (16 MB at most), a missing resource leaving an object's icon as it was; inside a `.WAP` every listed file read-only and folders taken from the entries' paths.
- **A root folder's title** (2026-12-14): a drive's root folder (`WPRootFolder`) is titled by its path, `C:\` (its directory has no name to give one; OS/2's own title for it is not documented).
- **A program's own icon in the Workplace classes** (2026-12-14):
  a program object (`WPProgram`) and a program file (`WPDataFile` of an `.EXE`) show the program's first icon resource (the lowest id;
  `WrpLoadModuleIcon`'s `idIcon` 0, Warpine's own), after an icon of the object's own or a package's and before the class's or the type's;
  read once per process and kept, 4096 programs, at most 1024 of them with their icons (the others show the class's or type's icon, and are not read again).
  `ICONFILE` and `ICONRESOURCE` replace each other: the newer one is kept.
  The help window's Print takes the first free name of `C:\HELP.TXT`, `C:\HELP1.TXT` … `C:\HELP999.TXT`.
  `assets/src/os2_icon.py` writes a picture's pels at least half opaque in their colour and the rest transparent (OS/2 icons have no alpha).
- **`.WAP` reads in flight** (ADR-0170): at most 512 MB of `.WAP` files read outside the drive manager's lock at once, and one read of a package at a time; past that a call reads under the lock.
- **TYPE inside a package** (ADR-0170): a file only the drive reaches is read whole, up to 64 MB.
- **The help window's menu bar** (ADR-0146, replacing round six's row of buttons):
  Services (Search, Print), Options (Previous, Contents, Index) and Help (Using help, WPHELP.HLP's own panel 300, whatever the instance's libraries), with the search field kept below the viewer; their IDs and labels Warpine's own; at most 200 results; Print writing plain text to `C:\HELP.TXT` (or the next free `HELPn.TXT`).
- **Help text a program makes, and what the help window tells it** (ADR-0254):
  - at most 64 texts at a time, of 32 M pels of pictures together, and 64 fonts in each; one begun while a text is asked for and not given as the answer ends with the question; an `HDDF` is a number from D000h to DFFFh; `DdfInitialize` takes a buffer size up to 61440 and does not use it;
  - a page is shown before its texts are asked for, one after the other; a page gone back to keeps them; what no longer fits the page's limits is left out;
  - the first page of a help window is `OPEN_PAGE`, each later one `SWAP_PAGE`; `OPEN_HISTORY` and `OPEN_LIBRARY` are never sent;
  - two `DdfText` calls stand side by side, with nothing between them; the width of a list's terms is counted in characters of the system font; a metafile's rectangle is in pels;
  - the push buttons are rows in a strip at the bottom, there only when the library defines a control area or the instance has a tutorial; Back and Forward are the panel before and after in the contents;
  - the numbers of some `HMERR_DDF_` errors come from the Toolkit's header alone, no page says which call gives them (marked *own* in the lists of errors);
  - a desktop window answers `HM_QUERY` for `HMQW_INSTANCE` while a text is asked for, as the example of `DdfInitialize` needs.
- **A DBCS library's search**: a match starts on a character of the library's code page (its lead bytes from `locale::is_dbcs_lead_byte`, not the library's own NLS table), and a pair matches byte for byte, never case aside.
- **A pull-down over controls** (`pm_input.rs` `pulldown_open`):
  while a frame's or a dialog's menu bar has a pull-down open, the pointer goes to the frame, whose default processing hands it to the menu, not to the control under the pull-down.
- **The LaunchPad's drawers** (ADR-0192):
  a drawer's look (a bordered column above its button, a small arrow in an 8-pel strip over each icon), its size (eight objects), what closes it (Esc, another drawer, a click on a button, the bar's end), and its saved record's layout are Warpine's own; Warp 4's drawers are known only from pictures.
- **Frame states**:
  a desktop dialog's `WM_MINMAXFRAME` and `WM_SIZE` going to its own procedure; `QWS_FLAGS` computed from the frame's state and a write to it ignored, `FF_SELECTED` set with `FF_ACTIVE`;
  `WinSetActiveWindow` refusing a disabled frame and giving a minimized one the focus (and `WinQueryFocus` naming it); `WinSetMultWindowPos` making its positions first and the state changes after all clients have answered;
  a `SWP_ZORDER` behind a window that is no sibling leaving the window where it is.
- **Large pointers scaled** (`sdl_renderer.rs` `fit_pointer`): a pointer image past the desktop protocol's 128 × 128 is scaled down by the nearest pel, both sides by one factor, its hot spot with it.
- **GPI segments** (ADR-0250):
  - calls inside each other at most 64 deep, 65 536 preserved values, 64 MB a presentation space and 256 MB a process; the bits of `GpiDrawBits` copied; an element's error ending the whole drawing with that error;
  - `GpiSetStopDraw` ending a drawing with a warning and `TRUE`; a dynamic drawing that is stopped leaving its rest; `GpiRemoveDynamics`' range holding for the next `GpiDrawDynamics`;
  - a dynamic segment's pictures drawn in exclusive-OR whatever their raster operation, the box of its opaque texts left out;
  - a drawing waiting for other threads' calls on the space that came before it, and refusing those after it;
  - boundary data taken before clipping and without invisible segments; `DCTL_CORRELATE` stored only;
  - an open area or path given up with a warning where a segment opens, closes or is deleted, an error in a drawing;
  - the viewing transform of a called segment ignored; the open segment's transform not settable (`PMERR_INV_IN_SEG`); `GpiPlayMetaFile` refused in a segment;
  - `GpiPop` past what the segment preserved bringing back none; `GpiSavePS` / `GpiRestorePS` leaving the segments, the modes and the viewing transform as they are.
- **GPI markers, images and flood fills** (ADR-0250):
  the marker shapes and their box of 9 pels; a cross for a symbol the default set lacks; a marker in a path only starting a new figure; an image's pels not scaled by the transforms, its position kept; floods over pels that touch side by side.
- **GPI's identifiers, colour tables and devices** (ADR-0250):
  - `GpiCreateLogFont` with identifier 0 changing the default font; `GpiDeleteSetId(LCID_ALL)` deleting nothing while one is selected;
  - `LCOL_REALIZABLE` without effect; `GpiQueryRealColors` counting the 2^24 colours by value; no kerning pairs;
  - `DevQueryDeviceNames` telling one device, "Warpine PDF Printer", with the data type `PM_Q_RAW`; `WinGetPS`' and `WinBeginPaint`'s spaces having a device context of their own, which goes with them;
  - `GpiCharString` taking up to 4096 bytes, where the page says 512.
- **64-bit guest-physical addresses** (ADR-0203):
  the staging, and the `u32` accessors kept for 32-bit and 16-bit code; stage 2's region table:
  at most 8 regions besides the low memory, 2 MB aligned; stage 3's accessors:
  no region past 4 GB holds Warpine's protected structures, the shared arena or the thread-local page, so past 4 GB only the region's bounds are checked.
- **The PDF printer's queue and job properties** (ADR-0238, `print_forms.rs`, `pm_jobdlg.rs`, `spl_records.rs`, `pmspl.rs`):
  the names (queue, printer, port and driver `PDF`, device `Warpine PDF Printer`), the comment, the priority and the empty separator and parameter strings of the records; no jobs at levels 4 and 7, as a job is printed at its end;
  `NERR_BufTooSmall` for no room for the records and `ERROR_MORE_DATA` for none for their strings, nothing returned in either case, though the reference lists both codes without telling them apart;
  job properties past their length's place taken as none when all zeroes; the dialog's look and texts, over the program's active window; `DPDM_CHANGEPROP` as `DPDM_NONE`; `PDF;` as `PM_SPOOLER`'s defaults in the system profile;
  `SplQmOpen` with no data type taken as raw; a second `SplQmStartDoc` as `PMERR_ENDDOC_NOT_ISSUED`, `SplQmEndDoc` before a document as `PMERR_STARTDOC_NOT_ISSUED`; at most 256 spooler handles a process;
  raw data of a printer DC replacing its pages, and its file ending in `.PRN` unless it begins as a PDF file.
- **The on-screen keyboard** (ADR-0215 stage 7, `gui/desktop_server/screen_keyboard.rs`): OS/2 has none.
  When it opens and closes, its keys, looks and sizes, the desktop moved up under it, the 400 ms it waits after a tap, `WRP_INPUT_ADDRESS` (6), and the labels an engine gives its keys are Warpine's own; not tried on a real touch screen.
- **Touch input** (ADR-0240, `gui/touch.rs`, `sdl_renderer/touch_press.rs`, `pm_touch.rs`): OS/2 documents none.
  10 pels count as resting, half a second as a long press, 16 pels as a line; a long press is button 2; a finger's press reaches the program when it moves or lifts; one finger scrolls what has a scroll bar with a range, or a list longer than its box; dialog controls taken from 12 pels beside them, sizing borders from 12 pels inside; `SV_SWAPBUTTON` not applied; list boxes answering `WM_VSCROLL`.
  No real touch screen has been tried.
- **Text and lines in the PDF** (ADR-0239, `page_record.rs`, `print_pdf.rs`):
  8 MB of items a page, or pictures made of 32 pages' worth of pels, what is drawn after them one picture; at most 32 printer DCs a process; dashes measured along the line, the pattern begun anew at each figure; an operation clipped by more than 64 rectangles a picture; 65,536 different characters a document, `DEVESC_ERROR` past them; Type 3 fonts; a line of one pel as a line of 1/96 inch.
- **The PDF printer** (ADR-0202, `pmspl.rs`, `print_pdf.rs`):
  one printer, its queue `PDF` (or none named); its page A4 at 96 dpi, 794 × 1123 pels;
  jobs as PDF 1.4 files in `C:\SPOOL`, named `<DOCUMENT>-<n>.PDF` from the document's letters, digits, `-` and `_` (spaces and dots as `_`, at most 32, else `JOB`) and a number counted per process, passing over numbers the folder's files already have;
  a blank last page after others dropped at `DEVESC_ENDDOC`; the job's number given as a `USHORT` when `*plOutCount` ≥ 2; `DEVESC_QUERYESCSUPPORT` answering `DEV_OK` for its five escapes; 1000 pages and 64 MB of items a job, 256 MB a process;
  an unfinished job dropped by `DevCloseDC` (the PM Reference may end it instead); `OD_DIRECT`'s `pszLogAddress` (a port for real printers) held to the same names as a queue; `CAPS_FAMILY` `OD_QUEUED` for both kinds.
- **Geometric widths under a transform** (`pm_xform.rs` `Xform::width`):
  the width is scaled by the square root of the transform's area factor, exact for a uniform scale and the geometric mean of the two scales for a non-uniform one, not widened along the line's direction.
- **Bitmap pattern sets** (`pm_gpi.rs` `bitmap_pattern_rows`):
  a pattern bit is set where the bitmap's pel is not black, colour bitmaps reduced the same way; only its lower-left 8 × 8 pels, bits past a smaller bitmap's edge clear; a font's identifier refused as a pattern set; a deleted bitmap still tagged falls back to the `PATSYM_*` pattern; tags kept by `GpiResetPS` below `GRES_ALL`, as logical fonts are.
- **The Window List window** (ADR-0192, `apps/wpshell/taskbar.c`):
  its layout and buttons (Show, Hide, Close, Tile, Cascade), closing after an action but Hide, Tile's grid (columns of the smallest square) and Cascade's three-quarter sizes a title bar apart, minimized frames restored to be arranged.
- **Subclassed controls repainted, dismissed dialogs hidden** (`pm_controls.rs`, `pm_types.rs`, `pm_dialog.rs`):
  a subclassed built-in control Warpine repaints (its parent's `WinEndPaint`, its dialog's paint, a change of its state) is invalidated, its `WM_PAINT` coming through its queue, rather than painted on the spot; `WrpBuiltinWindowProc(WM_PAINT)` validates the whole control.
  `WinProcessDlg` shows a hidden dialog once no key and no command waits for it, and brings a dialog on the desktop to the top.
- **The destroy-window, code-page changed and find-word hooks** (`pm_destroy.rs`, `pm_codepage.rs`, `pm_drawtext.rs`):
  the destroy-window hooks are called once every `WM_DESTROY` of a destruction has returned, one call per window sent it (built-in controls too), in that order, each its own queue's hooks, and their result is not looked at;
  the code-page changed hooks are those of the queue `WinSetCp` names, called on the calling thread, `usOld` / `usNew` the low 16 bits;
  a find-word hook is asked only when `DT_WORDBREAK`'s default break falls before the line's end, once per `WinDrawText` call, `ich` the first byte whose prefix is wider than the rectangle, the line then broken before `*pichStart` (drawn and counted up to it;
  `*pichEnd` and `*pichNext` not used), and a start of 0 or past `ich` keeps the default.
  A `BMSG_FRAMEONLY` / `BMSG_DESCENDANTS` broadcast reaches a frame that was not subclassed through Warpine's frame control.
- **A WE procedure's result past 32 bits** (`Loader::we_narrow`):
  taken by Warpine as a pointer into the high-memory window, lowered; any other value past 32 bits keeps its low half, as before (the 64-bit result itself still reaches a WE caller of `ReturnLast`).
- **A WE hook's `QMSG` and `SMHSTRUCT`** (ADR-0188):
  the 64-bit layouts are the SDK headers' own, measured with clang; OS/2 has no 64-bit PM to compare with. Warpine's choices:
  the `QMSG` is a copy below the stack, its changes narrowed back when the hook returns (a hook that keeps the pointer past its return sees a stale copy); the message parameters whole only where Warpine has them (`WinGetMsg`, `WinPeekMsg`, `WinCallMsgFilter`); a value the hook writes past 32 bits into a modal loop's, the tracking loop's or playback's `QMSG` keeps its low half.
- **The check-message-filter, message-input and device-context hooks** (ADR-0026):
  the *PM Reference* gives the calls and their arguments, not every circumstance. `HK_CHECKMSGFILTER`:
  a call without a range (0, 0) asks nobody; `WM_QUIT` is not asked about; a message is asked about once a call, one just like it sharing the answer; what the hook writes into the `QMSG` is not kept; `WinWaitMsg` passes `PM_NOREMOVE`.
  `HK_MSGINPUT`:
  asked only when nothing else waits, one thread at a time, the hook set last first until one gives a message, which is then told `fSkip` TRUE; the pointer's place is the `QMSG`'s `ptl` on the desktop;
  `WinWaitMsg` asks nobody, nor does anything while a journal is played; told there is no more, `WinGetMsg` and a modal loop ask again only after their next message; the host's own report of a pointer the hook moved may still be recorded.
  `HK_WINDOWDC`: only for `WinOpenWindowDC`'s device contexts, its answer changing nothing, the FALSE call after the destroy-window hooks.
- **Changes in a modal dialog's loop**: they reach a subclassed control as in a call of the program's (`BM_SETCHECK`, `WM_SETWINDOWPARAMS`); the standard dialogs' own field texts are still set directly.
- **A WE program's `DRAGTRANSFER` and `OBJCLASS`** (ADR-0188): the 64-bit layouts are the SDK headers', measured with clang.
  Warpine's choices:
  `cb` set to the 32-byte size; `DrgDragFiles`' tables refused past 4096 entries, as the handler refuses them; a transfer between programs of the two widths left unconverted.
- **A `DRAGTRANSFER` between the two widths** (ADR-0188):
  the receiver tells the record's width by its `cb` and gives the window a copy at its own, written back before an answer, a pass-on and a free; at most 16 copies a process; `DM_RENDERPREPARE`, `DM_RENDER` and `DM_RENDERCOMPLETE` the messages converted.
- **The character box's width** (`pm_text.rs` `char_box_width_milli`):
  `GpiSetCharBox` (and `GpiSetAttrs`' `CBB_BOX`) scales the glyphs along the baseline by the box's width against its height, and their advances, the text box and `GpiQueryWidthTable` with them;
  a box with no width or height draws as wide as high, and so does one with a negative width or height (the PM Reference mirrors its characters; `doc/TODOs.md`); the scale is held to 1/16–16, the glyph transform's reach.
  The glyphs of a scaled box take the transformed path (not the cached upright rasters).
- **A spin button's arrows over a picture** (`pm_spin.rs` `paint_spin`, `raised_box_over_picture`):
  with a picture the spin button shows (`WRP_PP_BACKGROUNDIMAGE`, its own or its owners'), its arrows are drawn with their edges only, the picture under their faces; a pressed arrow keeps its pressed face.
- **The desktop's tracking outline** (ADR-0089):
  a `WinTrackRect` on the desktop without a PS shows its outline as a compositor overlay in a halftone of black and white pels (OS/2 inverts), one at a time, the tracking program taking the desktop server's input while it shows.
- **Pressing a subclassed button** (`pm_dialog.rs` `press_dialog_button`):
  a dialog's key that presses a subclassed built-in button (a mnemonic, Enter, the default button, the arrows along an auto-radio group) sends it `BM_CLICK` with `mp1` TRUE (the up-click, the click itself) through its procedure, and `WinDefDlgProc` returns TRUE when the chain ends;
  a pointer's click on a subclassed button, and the other buttons of its radio group losing their check, still go to the built-in control directly.
- **A click's state changes through a subclass** (`pm_dialog.rs` `click_button_result`, `pm_button.rs` `select_button_through_subclasses`):
  a subclassed auto button whose check state a click changes is sent `BM_SETCHECK` through its procedure, after the owner's notification is posted; only buttons whose state changes are sent it; Warpine's own calls (no guest call under way) still change it at once.
  The PM Reference says only that the auto styles change their state themselves.
- **A WE playback hook's message** (ADR-0188): the upper halves of the parameters it writes are dropped, as the messages played (keys and the pointer) hold 32 bits only.
- **The desktop server's starting colours** (ADR-0204):
  `WARPINE_DESKTOP_COLORS`, the user profile's saved table as hexadecimal RGB values separated by commas, passed by the program that starts the server (none from a package's process), taken only at the server's start.
- **A frame's messages** (`pm_destroy.rs` `message_route`, `frame_passes_on`):
  a standard frame not subclassed takes posted, sent, dispatched, cross-program and DDE messages in Warpine's frame control, which passes `WM_COMMAND`, `WM_CLOSE` and the action bar's `WM_INITMENU` / `WM_DRAWITEM` / `WM_MEASUREITEM` on to its client, as the PM Reference says; Warpine's own choices:
  `WM_MENUSELECT` and `WM_MENUEND` passed on whichever menu sent them, and `WM_CONTROL`, `WM_HELP`, `WM_VSCROLL` / `WM_HSCROLL`, `WM_CONTROLPOINTER`, `WM_SAVEAPPLICATION` and DDE's messages too (the frame controls' notifications, the Shell's Shut down, a conversation with the program); any other message, `WM_USER`'s too, goes to `WinDefWindowProc` for the frame, not the client.
  The client gets a passed-on message with its own handle, the send hooks with the frame's.
- **Message interest and journal playback** (`pm_interest.rs`, `pm_journal.rs`):
  without a message-control hook `WinSetMsgInterest` / `WinSetClassMsgInterest` return FALSE; the hook gets the class name in a block of Warpine's (a window's class for `MCHK_MSGINTEREST`);
  a message of no interest is dropped, and one to be auto-dispatched sent, where `WinGetMsg` / `WinPeekMsg` would return it; `SMI_RESET` refused for a class; a window's setting for the message before its `SMIM_ALL`, then its class's;
  at most 256 settings a window or class and 256 classes.
  Playback: only `WinGetMsg` with nothing else to read plays (and, since round eight P2, `WinPeekMsg`, once a call:
  a message due later returns FALSE without waiting, and the call made after a due one reads without playing again;
  and since round nine P1 a modal dialog's loop, as `WinGetMsg` does, its message interest too, a message to be auto-dispatched going to its window without the message-filter hooks seeing it);
  a delay above 50 ms is waited for in steps of 50 ms, asking again; only `WM_CHAR` and the pointer messages are played (as input to the focus window and the window under the point);
  the hook is moved on (`fSkip` TRUE) at the next playing call, not at once; one thread plays at a time; hardware input arriving meanwhile is dropped; setting or releasing a playback hook starts the next one at its first message.
  Input that message interest drops or auto-dispatches is not seen by the journal-record hooks, which see what `WinGetMsg` / `WinPeekMsg` return; a message for no window (`WinPostQueueMsg`) has no interest setting.
  Chained guest calls take at most 8 arguments.
- **Password fields and the input type** (ADR-0197): an `ES_UNREADABLE` field's Copy and Cut copy nothing (Cut deletes); an asterisk per character; through the desktop server only the active client's input type applied.
- **A VIO window's composition** (ADR-0197): IBM Plex Mono a cell high, light grey on black (attribute 0x07), whatever the cursor cell's own attribute.
- **A folder's Find...** (ADR-0129):
  its dialog and layout, the results as shadows in the `C:\WARPINE\FIND` folder titled "Find results" (its shadows taken out before each search), at most 4096 objects, 16 folders deep and 4096 folders listed, `WPMENUID_FIND` 0x0027.
- **Warpine's own applications as WE programs** (ADR-0148):
  the `<name>_we.exe` names; `make install-we` putting them in the 32-bit programs' places under the same names; a WE HOST naming no aliases (TCPIP64 has no `gethostbyname`), each address once.
- **The C runtime's temporary files and stream scanf**:
  `tmpnam`'s names (`T` + the process id's low four hex digits + a counter's three `.TMP`, in TMP's, else TEMP's, else the current folder; `L_tmpnam` 260, `TMP_MAX` 4096), `tmpfile` removing its file at its close, `freopen(NULL, …)` allowing only the access the handle has, `fscanf` keeping consumed the characters a number did not use.
- **A package's temporary folder** (ADR-0165): `TMP` and `TEMP` naming `C:\WARPINE\DATA\<ID>\TMP` in a package's process, in place of the starter's.
- **libc++'s C calls and `std::exception_ptr`** (ADR-0103 update 2026-12-17):
  `aligned_alloc` refusing alignments above the heap's 16 bytes (EINVAL), `system` running `COMSPEC` (else `CMD.EXE`) with `/C` and `system(NULL)` non-zero, `mblen` with one byte a character (`MB_CUR_MAX` 1), `at_quick_exit` holding 32 functions, `timespec_get` in hundredths of a second;
  the exception header's `referenceCount` / `primaryException` words in front and the dependent class `WRPNC++\1`; `C:\TMP` made when drive C is mounted.
- **PING, HOST and HOSTNAME in Rust** (ADR-0148):
  HOST asking `getaddrinfo` / `getnameinfo` at both widths, so its 32-bit build names no aliases either; `warpine_os2::net`'s `lookup` keeping each address once (at most 16) and the first canonical name, `IcmpSocket::recv_from` waiting through `select`.
- **A refused WE call's answer** (ADR-0188):
  a PM call (PMWIN, PMGPI, PMSHAPI, HELPMGR, PMSPL, PMCTLS, PMDRAG, PMWP, but those returning an error code) whose arguments cannot be passed returns 0 (a PMGPI call its own failure value) with `PMERR_INVALID_PARAMETERS` (`PMERR_INSUFFICIENT_MEMORY` without memory for a structure's copy).
- **A sign-extended resource mark** (ADR-0188): a WE program's `HELPINIT.phtHelpTable` of `0xFFFFFFFFFFFFxxxx` (`MAKELONG(id, 0xFFFF)` sign-extended) taken as the resource mark `0xFFFFxxxx`.
- **Session restore** (ADR-0199):
  the record's text format and its place (`WrpWPS:Session`, keys `P0`–`P31`), the 32-record bound and the field limits (260 / 1024 / 260 bytes), recording as `WM_SAVEAPPLICATION` is dispatched to an `FCF_TASKLIST` frame (OS/2's own mechanism is undocumented), only the first frame's place kept, `ask` as the default with a Yes / No box and `WPSHELL /RESTORE` are Warpine's own.
  Packages (ADR-0199):
  recorded by the Shell's `RecordSession` (asked once a process, as the frame dispatches `WM_SAVEAPPLICATION`), under keys `S0`–`S31` of the Shell's own, at most 4 of one program (code review of push 2), the main program as its `.WAP` in `C:\WARPINE\APPS` and another as its path through it, with no start-up directory;
  Shut down ending the Shell once the other programs' switch entries are gone or after 10 s.
- **WM_INITDLG sent**:
  `WinDlgBox` disables its owner before it sends `WM_INITDLG` (the PM Reference describes `WinDlgBox` as `WinLoadDlg` then `WinProcessDlg` without saying when the owner is disabled); the focus left where the dialog put it (on the first tab stop) unless the procedure moved it, either answer, and the first control's focus notification sent only if it still has the focus (code review of round eight:
  a procedure that moved the focus and answered FALSE gave the first control a stray `EN_SETFOCUS`); a modeless dialog destroyed during `WM_INITDLG` still has its handle returned by `WinLoadDlg` / `WinCreateDlg`, a modal one makes `WinDlgBox` return `DID_ERROR`.
- **The host clipboard's re-read** (ADR-0108):
  once the host has reported an outside change, the desktop server reads the host's text for a program's `ClipboardGet` only when its copy is older than 1 s (until then, at every call), trusting the events in between; Warpine's own figure.
  The host gets a program's text at most each 100 ms, the last one always.
  Since round nine P4 an event within 500 ms of one of the server's own sets (at most 4 waiting) is taken for that set's echo, not an outside change (`ClipboardWatch`); a host that sends no echo has its first outside event taken for one, so it is reread at every call a little longer.
- **The package starter** (ADR-0200, Warpine's own design):
  its packets, the variables a relay passes on (a Warpine parent's, never Warpine's settings), the limits (64 arguments, variables and descriptors, numbers below 1024, 1 MB a request), the helper ending 5 s after nothing is held or running, the started package joining the relay's process group where it can, and a refused or unanswered request (15 s) falling back to running without namespaces;
  at most 64 connections, a request whole within 10 s, the thread directory held to Warpine's names beside the pipe session;
  only processes in the helper's own mount namespace served, a starter with running children leaving the helper to its 5 s;
  the package placing its passed descriptors itself from `WARPINE_PLACE_FDS`, honoured only from its parent, a request past the limit told why, the settings and `.allowed-starts` read through a bound, a cut line left out;
  a requester known as a package's by its ancestors' package records (64 steps at most), refused when it is the package's own process, given the restrictions it was started with otherwise;
  a package's start from inside its namespaces brought by its anchor over a connection the anchor makes, with the restrictions it passes on, never for its own ID;
  at most 256 links and 8 running a package, half of the connections for all packages, 2 s for a process left behind; a started package's network and sound narrowed to its starter's.
- **Allowing a package to start another** (ADR-0165, Warpine's own):
  one way per pair of IDs, whatever the target's signature, recorded in the keys directory's `.allowed-starts` by `warpine --allow-package-start` / `--forbid-package-start`, at most 1024.
- **START's sessions on the session's desktop** (Warpine's own):
  a windowed VIO session joins the session's desktop server as a PM program does (`WARPINE_DESKTOP=local` keeps it on a desktop of its own); `START "title"` titles that window (at most 60 characters, control characters dropped, a blank one ignored) and is not used for PM programs; a VIO window's switch entry has `PROG_WINDOWABLEVIO`; `/F`, `/B`, `/MAX`, `/MIN` and `/PM` still have no effect.
- **The 1.x program list over program objects** (Warpine's own):
  `HPROGRAM` is the `WPProgram`'s `HOBJECT`; `SGH_ROOT` (or NULLHANDLE) as a group is the desktop, another group a folder the object is moved into (one that is no folder fails with `PMERR_INVALID_PROGRAM_HANDLE`, the object destroyed);
  `PROGDETAILS` becomes `EXENAME`, `PARAMETERS`, `STARTUPDIR` and `PROGTYPE` (PM, windowable VIO, full screen); no executable is `PMERR_INVALID_PARM`; only `HINI_PROFILE` / `HINI_USERPROFILE`, another handle `PMERR_INVALID_INI_FILE_HANDLE`;
  `PrfDestroyGroup` destroys the folder with what it holds, never `SGH_ROOT`;
  the queries reading the object's record and its queued setup strings (an awake object as last saved), `PROGDETAILS`' strings after its 72-byte fixed part (no icon, no environment, `SHE_VISIBLE`, a zero `SWP`),
  `PROGTITLE`s by handle with their titles after them, the size needed without a buffer, `PMERR_BUFFER_TOO_SMALL` writing nothing, WE programs' structures at their width (2026-12-18);
  in a package's process (ADR-0170) its own program objects read from the Shell (`QueryProgram`), the desktop's titles its own objects there, none for another group, and no `STARTUPDIR` or `PROGTYPE` given to the Shell by `PrfAddProgram` / `PrfChangeProgram`.
- **Host settings and System Setup** (ADR-0204, 2026-12-16, Warpine's own):
  the settings file `$XDG_CONFIG_HOME/warpine/settings.toml`, its schema (`[drive-X]`, `[desktop] size`, `[sound] enabled`) and the `warpine --settings` commands;
  the order of the variables, CONFIG.SYS and the host locale for the country and code page; `COUNTRY=`'s path not read and only `CODEPAGE=`'s first code page taken;
  a mapped drive's label defaulting to its letter and a read-only one answering `ERROR_WRITE_PROTECT`; the profile application `WrpPM:Colors` (key `Table`, the 41 colours from `SYSCLR_SHADOWHILITEBGND`) and the Shell's desktop applying it;
  System Setup's pages, `/PAGE`, `/LIST` and `/APPLY`, the country it writes as `COUNTRY=nnn,C:\OS2\SYSTEM\COUNTRY.SYS`, and `SET LC_…=` lines only for aspects that differ from the region's and the language's, or where the country code does not tell the region.
- **Objects added to an open folder** (Warpine's own):
  `wpAddToContent` shows the object in each open view of the folder (folders only in the tree view, the Include page's criteria in the others); in a free-form icon view without a next icon position it is placed one row (48 pels) below the lowest icon at the left edge, or one column (80 pels) right of the rightmost when that row would leave the view.
- **Abstract objects dragged between processes** (Warpine's own):
  the item's container name `WRPHOBJECT:XXXXXXXX` (OS/2's Workplace Shell ran in one process, its `ulItemID` the object's pointer); a drag whose source window is not in this process, or has none, is taken as another process's; such an object is copied or shadowed but not moved.
- **The desktop's archives** (Warpine's own but for the Archive page turning archives on, its "Display recovery choices" choice and the three archives kept, which IBM's tip file describes, "Create archive at each system restart" is Warpine's wording for the first):
  the settings under the user profile's `WrpWPS:Archive`;
  archives at `C:\OS2\ARCHIVES\1`–`3` (1 the newest) holding `OS2.INI`, `OS2SYS.INI` and `CONFIG.SYS` with a `WHEN` file (`YYYY-MM-DD HH:MM:SS`), made at each `WPSHELL /DESKTOP` start, not at the system's;
  the recovery choices a PM window (OS/2 showed a text screen before the desktop), waiting 10 s by default, choosing the current files when the wait ends;
  a file put back is copied beside its place and moved there, so a reader sees it whole or missing for a moment; the desktop's own objects are not archived.
- **Action buttons in the Shell's notification window** (Warpine's own):
  a `NotifyEx` call's actions as push buttons 96 × 24 pels along the window's bottom, in their order; pressing one tells the caller the action and then that it was dismissed (reason 2), the close box dismissed alone, the 8-second timer expired (reason 1); a stacked window's place leaves room for the row whether or not it has one.
- **Folder backgrounds in every view** (ADR-0208, Warpine's own):
  the tree and details views show the folder's background as the icon view does, over the whole container, the details view's headings included; Warpine's host draws it from the containers' presentation parameters (ADR-0208); an RLE stream is read to its end of bitmap within the file, whatever the header's `cbImage` says; RLE24 is not taken.
- **Control backgrounds and wallpapers** (ADR-0208, 2026-12-17, Warpine's own):
  `WRP_PP_BACKGROUNDIMAGE` (0x7F00) and its `WRPBACKGROUND` value (mode, scale 1–16, a path of at most 259 bytes); `WRP_BG_FILL` / `WRP_BACKGROUND_FILLED_IMAGE` (3) and `BACKGROUND=...,F`;
  pictures of at most 16 MB and 3840 × 2160 pels, PNG or `.BMP`, kept 4 a process with 8 layouts;
  which controls fill with an inherited colour (static text, group boxes, check boxes and radio buttons, sliders, circular sliders, value sets, notebooks, dialogs, a frame's erase of its client) and which with their own only (fields, scroll bars' shafts);
  a picture inherited laid out over the frame's or dialog's whole surface.
  Readable text:
  WCAG 2.2's ratios measured against the 2nd and 98th luminance percentiles of at most 4096 pels behind the text's box, large text from 24 pels (19 bold), a default colour giving way to black or white, else an outline one pel in eight directions in black or white, a chosen colour always kept; focus marks held to 3:1.
  Users' drops:
  the mechanism `<DRM_WRPPRESPARAM,DRF_WRPCOLOR|DRF_WRPWALLPAPER>` with the value in the source name (`#RRGGBB`, `mode,scale,path`, `DEFAULT`), Ctrl for the foreground, a wallpaper refused with Ctrl, static text letting the drop through to its parent;
  `WM_WRPAPPLYPALETTE` (0x0FB8, mp1 a string handle of `FORMAT|VALUE`, mp2 `WRP_PALETTE_FOREGROUND` 1), taken by `WinDispatchMsg` before the window's procedure and given by a frame to its client.
  Records:
  the user profile's `WrpPM:PresParams`, keyed `PROGRAM|CLASS#ID/...` (a package's ID or the executable's path in capitals, at most 16 levels, 256 windows a program), the value `WRPPP1` then id, length and value of at most the two colours and the picture;
  applied at creation and once more when the top-level window is built (its first show by `WinShowWindow` / `WinSetWindowPos` / `WinSetMultWindowPos`, a dialog's start after `WM_INITDLG`, or the first message dispatched into a window made visible;
  the user's choice), windows of the same path sharing one choice, applied to all of them at a drop; the wallpaper cache's budgets of 64 MB of pictures and 64 MB of layouts (the newest kept past them); the palettes' Apply to...
  keeping its last 8 strings. The palettes:
  `WPSHELL`'s windows, not WPS classes and without object IDs, their swatches in `WrpWPS:Palette` (`Colors`, `Wallpapers`), the 24 colours and their names, the folders they list, the Fill mode by default; Apply to...
  listing the other processes' visible top-level windows with titles. The desktop:
  `C:\WARPINE\WALLPAPERS\wallpaper-07.png` filling it while its background was never set, the folder state's `FLDR_KEY_BGOWN` (22) marking one set.
  The outline around text that keeps its colour is two pels (`OUTLINE_PELS`, one before).
- **Key phrases, history, icon files and page numbers** (Warpine's own):
  key phrases typed in one entry separated by `;`, trimmed, written as an `EAT_MVST` naming `EAT_ASCII` once (the Control Program Guide's example shows the type on each entry; the format names it once), at most 64; the history shown read only, no entry added; the General page's icon file as an entry field with Find...
  (the standard file dialog over `*.ICO`), applied as typed when the file gives an icon, Undo and Default resetting it (Default to the class's icon, dropping an `ICONRESOURCE=` icon too);
  "Page n of m" as the status text, empty for a section of one page;
  a tabbed-dialog notebook's status line and page buttons under its page whenever a page is minor or has a status line, the buttons turning to the previous or next page in the notebook.
- **A folder's tree and details View pages** (Warpine's own):
  what the tree and details View pages hold (the Reference names `wpAddFolderView2Page` / `View3Page` but not their contents:
  lines and icon size from `TREEVIEW=`, icon size from `DETAILSVIEW=`, and a font entry each), their order (View 1, 2, 3 under one tab, minor pages), a tree view's normal icons at 32 pels, Invisible as `CV_TEXT`, a font typed as `points.face`, and which of `wpSetFldrAttr`'s attributes each view keeps (the tree's `CV_MINI` / `CV_TEXT` / `CA_TREELINE`, the details view's `CV_MINI`).
- **A folder's details class and Include criteria** (Warpine's own):
  an object not of the details class shows only `WPObject`'s fields in the details view; criteria are text (`FIELD OP VALUE` joined by `and` / `or`, left to right without precedence, at most 8 terms, values by type:
  `YYYY-MM-DD`, `HH:MM:SS`, decimal numbers), name the details class's fields only (no `CLASSCRITERIA` list of several classes), compare text without case and `=` / `<>` with `*` / `?` patterns, hold a class's own field for its objects only, and filter nothing when kept for another details class;
  `pfnOwnerDraw` gets the container's handle as its `HWND`; only `CMP_EQUAL` / `CMP_GREATER` / `CMP_LESS` (0 / 1 / 2) are defined, as the Reference gives their values and no others'.
- **The host's fonts** (ADR-0205, Warpine's own):
  the directories (fontconfig's defaults, none of its configuration), the walk's bounds, the 31-byte ASCII family names and their order of name records (Windows US English, another Windows language,
  Macintosh Roman language 0 taken as English), bold from `fsSelection` bit 5 or a weight of 600 and up and italic from bit 0 (the bits' meanings not read on the OpenType page itself), the names kept for IBM Plex,
  `GpiQueryFonts` listing each family once at the system size with `lMatch` its place from 1, `QF_PRIVATE` alone giving none, and a name Warpine only falls back for giving none;
  `usWeightClass` reported as 5 or 7.
- **The login session** (ADR-0206, Warpine's own):
  the desktop sized from the primary display's mode at the session's scale, bounded as the settings are; the variables passed only when unset; cage's `-s`; the installed Shell as the default program; a private Warpine session unless one is named.
- **Host faces chosen and listed** (ADR-0205, code review of group D, Warpine's own):
  name ID 1 before ID 16; of one style the normal width nearest 400 / 700; a listed face not yet drawn listing IBM Plex's metrics of its pitch; Plex-named host families left out of the list; the user's font directories walked first.
- **The Rust runtime's allocator** (ADR-0148, Warpine's own): size classes of 16 bytes to 32 KB, 64 KB slabs from 1 MB blocks, freed pieces kept by their class, a spin lock; larger allocations a `DosAllocMem` each.
- **The Shell during its recovery choices** (Warpine's own):
  while the Recovery Choices window waits, every request on `\PIPE\WARPINE\WPS` is answered 0 (refused, `WPSHELL /Q` too), since the profile the choice may put back is not read yet; once the window has gone, requests wait until the Shell is ready, as before.
- **Windows V4 / V5 bitmap headers** (Warpine's own):
  read only in `.BMP` files and resources, never in a program's `Gpi*` headers; `BI_BITFIELDS` only for 32-bit pels with the plain masks (red `0x00FF0000`, green `0x0000FF00`, blue `0x000000FF`), Windows' JPEG and PNG pels and other masks refused; a negative height (rows top-down) is refused as too large.
- **Each thread's details columns** (ADR-0191, Warpine's own):
  libwps's `WPObject` and `WPFileSystem` columns are a block per thread, kept until the process ends, found through a thread-local word; a thread without memory for one gets no columns.
  Classes are asked for their columns one thread at a time, a thread waiting at most 500 ms for another, and after four waits in vain not at all.
- **`WPDataFile`'s contents and associated icon** (Warpine's own):
  the associated program's icon is shown only where the file's type and extension have no icon in the library (Warpine's Breeze icons first), looked for once and again when its name, type or default view changes (not when a program's associations change), keeping the program's icon handle as it was then;
  contents are at most 4 MB either way; a write rewrites the file in place, keeping its extended attributes; `wpRenderFromClipboard` takes `CF_TEXT` / `CF_DSPTEXT` alone, written up to their first NUL, without checking the file's type.
- **Printing a plain text file** (Warpine's own layout):
  the default font, half an inch (48 pels at 96 dpi) from each edge, tabs every 8 columns, a line longer than the page wrapped at its average character width between two characters (a double-byte one takes two columns, as one of three or four bytes in UTF-8 does;
  at most 256 columns), a form feed starting a page, at most 4 MB of text, printed synchronously (the Reference calls `wpPrintPlainTextFile` "normally asynchronously"); "plain text" is a file whose types hold "Plain Text" or that has none;
  the menu's Print always uses the PDF printer.
- **A file's Type and Attributes details fields** (Warpine's own):
  Type is `wpQueryType`'s text (types separated by a line break) with a comparison equal when one type matches the criterion's pattern; Attributes is the letters R, H, S, A of the set attributes, in that order;
  the File page's Add dates its entry `YYYY-MM-DD` after the typed person and action; the Sort page offers WPFileSystem, WPDataFile, WPFolder and the folder's details and sort classes, with a choice of views laid out as three radio buttons.
- **The locale of running programs** (round nine S6 and ADR-0233:
  `WrpSetSessionLocale`, `WrpQueryLocale`, `WrpQueryLocaleInfo`, Warpine's own calls):
  the formats of every aspect change, the code page and the environment stay; a country the table does not know changes only the code; what was set stands for `C:\CONFIG.SYS`; a program takes it at its next message from the desktop server, with `WARPINE_DESKTOP=local` only the caller.
- **Programs in the user's languages** (ADR-0236, Warpine's own design):
  the folder `LANG` with `OWN`, and the names in it; each string falling back alone, menus and dialogs whole and only with the same ids, styles and attributes, accelerators with their menu; a DLL's file named with its extension;
  five signs written with a twin of the same shape; a text the code page cannot write counting as missing; the matching of languages (`zh_HK` reads `zh_TW`, any English serves a reader of English);
  the code page following a program's own language; `WrpQueryLanguages`; the *Language* field of a program object.
  `LANGUAGE` is GNU gettext's, but in CONFIG.SYS and in a program's environment the message locale comes before it.
- **Warpine's own texts** (ADR-0237, Warpine's own design):
  every translation, into Taiwanese Mandarin and Japanese, is Warpine's own and waits for readers; the English text as key, in PO files; mnemonics in brackets; translated titles of the Shell's own objects over unchanged names on the disk, and which objects count as its own (by place, class or object ID); lists sorted by the shown titles, folder patterns that match either title; what stays English.
- **fontconfig's configuration and host faces' names** (ADR-0205):
  a file's unknown markup ends its reading, keeping what came before; at most 256 KB a file, 128 files, 8 levels, 64 directories;
  the directories refused as too wide to grant (`/`, the home or one holding it, `/proc`, `/sys`, `/dev`, `/run`, `/etc`) and a relative `<dir>` without `prefix="relative"` left out;
  `GpiQueryFonts` names a host family's other faces "Family Bold", "Family Italic" and "Family Bold Italic".
- **What frees a drag's and the clipboard's things** (Warpine's own):
  the `DRAGINFO` given to another program anew before each `DM_DRAGOVER` and `DM_DROP`; a window's `DrgFreeDraginfo` and `DrgDeleteDraginfoStrHandles` on dropped host files without effect before `DM_DROP`; a clipboard bitmap that is selected into a presentation space left to the program; bitmaps and own formats gone from the clipboard once another program changed it.
- **The input method framework** (ADR-0215; stages 1 to 5 and 7 built, but the text around the caret:
  the service, its engine's messages, keys in PM and text windows, the candidate list, the mode indicator, the engine interface in Rust and C, engines as packages, the calls for programs; the rest to be):
  the input service and its engine protocol, the engines' sandbox with a session of its own, the manifest's `[input-engine]`, the interfaces `warpine_os2::ime` and `<wrpime.h>`, the code lookup engine's keys, the candidate list and on-screen keyboard, the windows' input types with the input method off for one that states none (now:
  text for a writable entry field or MLE and for a window that shows a `WinCreateCursor` cursor other than a frame; digits for a numeric spin button's field;
  in a text window, a line read is text, one with echo off a password, a single key neither), Ctrl+Space as the switch, the list's pages of as many as the engine has selection keys, nine without and its greyed characters,
  the indicator's places, the second a busy program has to say what its focus takes before its keys go on as typed, the second and a half input waits in all, `WrpSetWindowInputType` with its types,
  the user's list of input methods in the profile (`Warpine_Input`), Ctrl+Shift to the next, the right button on the indicator, the input bar (its parts, where it floats and when it moves, its place in the profile),
  and the calls WARPINE.54 to 56 are Warpine's own.
- **Input methods by a table** (ADR-0228):
  the selection keys in an engine's answer, ten at most, which label the candidates and set the page; key names shown as the composition; a code of no character given up; a digit after Array's symbol key ending the code; the modes' names.
- **Bopomofo** (ADR-0229):
  the editor's settings (DaChen keyboard, ten candidates a page, Space and Down for the candidates of the words before the cursor, forty syllables at most), which keys go to the program, and the file of learned words.
- **Pinyin** (ADR-0230): how letters become words (the costs of short forms and unfinished syllables), the keys, the Chinese punctuation, what is learned and how fast, and the file of learned words.
- **Japanese** (ADR-0241): the keys (those most Japanese input methods share), what of Mozc's conversion is left out, what is learned, and the files of the dictionary and of what was chosen.
- **What an engine learned** (ADR-0227): its place, that everything but `TMP` is kept, and `--clear-engine-data` are Warpine's own.
- **The input method calls** (OS2IM, ADR-0215 stage 4) follow IBM's specification and the Toolkit's header; where these are silent, Warpine's own:
  a process takes part from its first call; the first call's wait of half a second; which error code answers what; the one input method's number 1, name `WARPINE`, description and code page 1208;
  candidate lists of style `CLS_UNKNOWN` with pages of as many as the engine has selection keys; `CP_CURSORATTR_INVISIBLE` while a part is selected; an instance's own switch counting before the session's, and Ctrl+Space then switching it;
  a changed switch typing what is composed; a result dropped when a program takes its message and never asks for it; the focus leaving a window giving its composition up;
  `ImDestroyInstance` refused for a default instance and giving windows their default one back; a class of its own for the IM window; `IMR_CANDIDATE_SELECT` for a list that is the same but for the chosen one.
- **Window effects** (ADR-0216):
  which windows are shown at once, at most 16 closed windows fading, each right above the nearest frame that was beneath it;
  the durations (open 180 ms, close 150, minimize 200, the maximize morph 180, a menu's fade 90), ease-out cubic and the 90 % scale;
  the bilinear filter and the texture paths' tolerance (five levels a channel, more than one for at most one value in two hundred); a destroyed window's picture kept for its fade-out, a killed program's too;
  `WrpSetTaskbarButtonRect` and its bounds (128 buttons, coordinates to 32767), the middle of the bar for a window without a button, and that only minimizing, maximizing and restoring are animated, not a program's own sizing;
  the off switches' order (the environment, the host setting, the host's reduced-motion preference), and no motion until the host has answered;
  a menu's level that takes an open one's place not fading, and the shadow of a fading one going over from that of the levels at rest.
- **One table of settings** (ADR-0225):
  the options' names and the file's tables, the order of the sources (the file above `CONFIG.SYS`), protections switched off for one run only, the desktop's settings fixed when it starts, `WrpQueryHostLocale` (WARPINE.51).
- **OpenGL and Vulkan** (ADR-0217; stage 1 built 2026-12-25):
  one graphics process for each program, its messages, its limits (60 s for a call, 4 GB of swapchain images, four processes at a time);
  `VK_WRP_pm_surface` (unregistered with Khronos, with `sType` 1000999000) and what it answers for a window (its size as the one extent, a window gone `VK_ERROR_SURFACE_LOST_KHR`, one of another size `VK_SUBOPTIMAL_KHR`, its picture then from the top left);
  `VULKAN`'s ordinals; the 1.3 cap and the list of structures and extensions; unknown `pNext` structures left out; `vkEnumerateInstanceVersion` answering 1.0 without a driver; layers never loaded; the packages' `gpu` grant and `WARPINE_GPU`.
  Of stage 2:
  mapped memory as a copy, which calls send it and bring it back, that where the device has visible, coherent and cached memory the other types are said to be not visible (which may leave them in another order than the specification asks),
  no sparse resources, a present that waits a second at most for its picture and shows a later one at the next wait, 64 structures at most in an array the driver fills in;
  pointers and handles Vulkan ignores in the case at hand sent as none, where they cannot be read; pipeline creation feedback always "not valid";
  descriptor update templates (4096 entries at most) kept by the program's side and sent as plain updates; an update larger than a message sent in parts; a pipeline cache said to be as large as an answer (about 1 MB) at most;
  a program that names no version of Vulkan taken for 1.0.
  Of stage 5:
  which allocations are shared (512 and 4 GB at most) and their place in guest-physical memory; images with optimal tiling offered only memory that cannot be mapped, where there is any; images made with contents, or that the driver does not say it can share, bound to shared memory all the same.
  Of stage 3, OpenGL:
  `pglChooseConfig` giving the structure and not a list, the two configurations there are, `pglQueryCapability` answering 1 and `pglQueryVersion` 1.0, `pglIsIndirect` telling what the program asked for;
  `pglMakeCurrent` on another window refused while a display list is open;
  buffers of their own for two contexts on one window, emptied when the window changes its size, which is looked at when a context becomes current, at a swap, `glViewport`, `glFlush` and `glFinish`;
  the front buffer shown at `glFlush` once a program has drawn into it; swaps in the display's pace; no errors and no strings once the graphics process is gone; the header that makes `free()` of a configuration harmless;
  the list of extensions; GLU's filters for scaled pictures; the limits (256 contexts, 2^28 pels of buffers, 256 MB of data a call, 2^22 vertices a quadric).
  Of OpenGL ES:
  `EGL`'s and `GLESV2`'s ordinals; a configuration without `EGL_RENDERABLE_TYPE` wanted taken as any there is; a context of version 1 as `EGL_BAD_MATCH`; the window's size followed at a swap and before a frame's first drawing;
  arrays that cannot be read, or lie below 64 KB, switched off for the draw; no binary formats for programs, and Vulkan pipeline caches of an earlier run taken as empty; `GL_CONTEXT_LOST` told once; a swap interval of 8 at most;
  a debug callback never called; the lists of extensions; the limits (256 contexts, 1024 surfaces, 65,536 syncs, 2^28 pels).
- **The rest of GLU and PGL** (ADR-0217 stage 4):
  only triangles from the tessellator, no fans or strips; its grid (corners closer than about a billionth of the polygon's size become one) and its limits;
  the wording of GLU's tessellator and NURBS error texts, and which error is told first when several apply; `pglWaitGL`'s presentation space kept for the life of its context, and NULL for a direct context though both kinds draw alike here;
  the window's messages not held back while its front bitmap is grabbed (the book says `WM_SIZE` waits), only the size of its buffers; `pglUseFont`'s bitmaps from pels at least half covered;
  which logical font `pglUsePMBitmapFont` means (the header alone names it); `pglCopyContext` refused for the current context, and without the raster position;
  accumulation buffers of 16 signed bits, refused in display lists, 2^26 pels of them at most.
- **Blockers closed by Warpine's own design** (ADR-0218):
  `DosSysCtl`'s function 2 answering "not being debugged", under `--gdb` too, and every other one `ERROR_INVALID_FUNCTION`;
  `DB_RAISED` / `DB_DEPRESSED` as 0x0400 / 0x0800, which sides take which system colour, their corners, their `clrBack` interior and their refused combinations;
  elliptic, rounded and polygon regions holding what the shapes paint, and their errors; `FNTM_COLORCHANGED` sent when the user gives the font dialog's sample a colour of the Color Palette, and `clrFore` / `clrBack` written back;
  the read-only check box of the file dialog, its flags `WRP_FDS_READONLYBOX` / `WRP_FDS_READONLY` and that a program has to ask for it.
- **The process manager** (ADR-0231): all of it, OS/2 having had none:
  its look, its keys and Ctrl+Shift+Esc, what counts as *not answering* (five seconds), as a program's memory and as one run of a package, `SC_CLOSE` posted to every closable frame for *Close*, the questions, and `CMD_PROCESSES` (0x10001) in the system menu.
- **Package updates** (ADR-0232): how versions compare, the question and its wording, no running of a newer version beside the installed one, older ones refused, the key held against the installed file, and not while the package runs.
- **OpenPGP signatures for packages** (ADR-0226):
  `WAP.KEY` and `WAP.PGP` and what is signed, the accepted keys and hashes, an expired key, or one that never expires, warned of and not refused, an unreadable key revocation refusing the certificate, one by a designated revoker not counted, `wap sign`'s choice of the key and the tools' options (addendum of 2026-12-25);
  trust for a key and an ID together, what the question says and where it is not asked, the record's form, an ID's move from its `WAP.SIG` key with the user's grants, and what is left out of a certificate that is kept;
  on the desktop, the Shell's box, its wording and default, one question at a time, the dark veil behind every system-modal box, the answers without mnemonics, anything gone wrong taken as no answer (a Shell that does not start too), warnings by notification, and the second reading held to the first one's SHA-256.
- **Missing calls and Warpine's version** (ADR-0245):
  which of them come before 1.0, later or never; that a WE program is refused, and its message; that a 32-bit program ends at such a call, with `TC_EXCEPTION`; what the call answers under `calls.missing = "fail"`; `WrpQueryVersion` and its structure that grows at the end.
- **The calls under abuse** (ADR-0244):
  `soclose` ending the calls that wait on the socket with `SOCEBADF`; `ERROR_BAD_PIPE` for a `DosConnectNPipe` whose pipe's last handle is closed; `ERROR_INTERRUPT` for a `DosCopy` that is interrupted;
  a call failing where its buffer runs on into memory the program only reserved or does not have (OS/2 would trap in many of them);
  `WinProcessDlg` of another thread's dialog, and a file or font dialog with a parent or owner that is no window, failing with `PMERR_INVALID_HWND`.
- **Thread-local variables of WE programs** (ADR-0248 addendum 2027-01-01):
  the sizes of a thread's area and the room for DLLs in it; the two fixup sources and the two fields of the WE extension's version 2; `%fs:8`; `ERROR_BAD_DYNALINK` for a module of the other version; `WrpAtThreadEnd`, when it runs and its 1024 routines.
- **The C library's own errors** (`own:` in `targets/libc_errors.toml`):
  `EIO` for what OS/2 answers and no `errno` fits; `EOVERFLOW` for a size times a count past a `size_t`; `EINVAL` from `fgets` without room and from `setvbuf`; `EEXIST` when `tmpnam` finds no free name; the numbers, which are BSD's.
- **Limits found by the full review** (2027-01-02):
  the answers of one `RexxVariablePool` call at about 64 MB, the rest getting `RXSHV_MEMFL`; 32 levels of dialog items in a resource script; a derived metaclass's name cut at 255 bytes;
  `XCOPY /S` leaving out its own target where it lies in the source (OS/2 is said to refuse such a copy).
