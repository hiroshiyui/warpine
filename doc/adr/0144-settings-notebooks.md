# ADR-0144: Settings notebooks

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:**
  - IBM's *Workplace Shell Programming Reference* (`doc/references/os2toolkit/`, cited only):
    - the settings methods: `wpAddSettingsPages`, `wpInsertSettingsPage`, `wpclsQuerySettingsPageSize`, `wpclsSetSettingsPageSize`, and `SETTINGS_PAGE_REMOVED`;
    - the pages: `wpAddObjectGeneralPage`, `wpAddObjectWindowPage` ("Standard Options"), `wpAddProgramPage` and `wpAddFolderSortPage`;
    - the window settings: `wpQuery/SetButtonAppearance`, `wpclsQueryButtonAppearance`, `wpQuery/SetMinWindow` and `wpSetConcurrentView`;
    - the folder sort methods `wpQuery/SetFldrSort` and `SORTFASTINFO`;
    - the `PAGEINFO` structure;
    - the setup keys `CCVIEW`, `HIDEBUTTON`, `MINWIN`, `ALWAYSSORT` and `DEFAULTSORT`.
  - Open Watcom's `pmwp.h` (`vendor/watcom/h/os2/`): `PAGEINFO`'s layout and `SETTINGS_PAGE_NUMBERS`.
  - The notebook control (`WC_NOTEBOOK`, ADR-0042).

## Context

The object pop-up menu has no Settings item yet. `OPEN_SETTINGS` opens nothing. The settings methods that let a class add pages are missing, and so are the pages a user changes an object through.

The Reference documents the methods, the setup keys and `PAGEINFO`. It does not document:
- what each page shows;
- the order in which pages are inserted;
- the values of most of the constants.

## Decision

1. **The Settings view.**
   - `wpOpen` with `OPEN_SETTINGS` opens a frame whose client is a `WC_NOTEBOOK` in the Warp 4 look (`BKS_TABBEDDIALOG`: the tabs in a row on top).
   - The view is registered as "Settings", so its caption is "*title* - Settings". It is an open view (`USAGE_OPENVIEW`), so the concurrent-view rules and `wpSwitchTo` apply to it.
   - Its page area has the size `wpclsQuerySettingsPageSize` gives, in dialog units. `wpclsSetSettingsPageSize` changes that size for the class.
   - The pop-up menu gets "~Settings" (`CTXT_SETTINGS`, `WPMENUID_PROPERTIES`) after Open. `OBJSTYLE_NOSETTINGS` and `CLSSTYLE_NEVERSETTINGS` remove the item and refuse the view.
2. **Pages.**
   - Once the notebook is made, the view calls `wpAddSettingsPages` on the object.
   - `wpInsertSettingsPage` takes `PAGEINFO`. The page window is `hwndPage`, or else the dialog `dlgid` from module `resid`, loaded with `pfnwp` and `pCreateParams`, with the notebook as its parent and owner. `pszName` is the tab's text.
   - A page goes in **first** unless `usPageInsertFlags` asks for `BKA_LAST`, or for `BKA_NEXT` / `BKA_PREV` of `ulPageInsertId`. This follows the Reference: a class that calls its parent first puts its own pages above its ancestors' pages.
   - `WPObject` adds General, then Window, so its notebook reads Window, General.
   - A page's `idDefaultHelpPanel` and `pszHelpLibraryName` are kept with it.
   - Removing a page: a `wpAdd…Page` override that returns `SETTINGS_PAGE_REMOVED` removes that page.
3. **Notebook buttons.**
   - Undo, Default and Help are notebook buttons (`BKM_SETNOTEBOOKBUTTONS`), shared by all pages.
   - Undo and Default go to the top page as `WM_COMMAND` (`WPSETTINGS_UNDO`, `WPSETTINGS_DEFAULT`).
   - Help shows the top page's help panel through `wpDisplayHelp`, or else the object's default help.
   - Built-in pages apply each change at once, as it is made. There is no OK button.
   - Undo restores the values the page had when it was made. Default restores the class's values.
4. **The built-in pages.** Their layouts are Warpine's own, and each has its panel in `WPHELP.HLP`.
   - **General** (`WPObject`): the title, which is applied while typing unless the field is empty, and the icon.
   - **Window** (`WPObject`, "Standard Options"):
     - button appearance: hide, minimize or system default (`wpSetButtonAppearance`, `HIDEBUTTON=`);
     - minimize behaviour: hide, minimize to the viewer or minimize to the desktop (`wpSetMinWindow`, `MINWIN=`);
     - open behaviour: show the open window or create a new one (`wpSetConcurrentView`, `CCVIEW=`).
     - These three values are kept with the object's state.
     - Views opened later get the hide button or the minimize button.
     - A view minimized under `MINWIN_HIDDEN` hides instead.
     - Warpine has no minimized-window viewer, so "viewer" minimizes to the desktop.
   - **Program** (`WPProgram`): the path and file name, the parameters and the working directory, through `wpSetProgDetails`.
   - **Sort** (`WPFolder`):
     - a list of the details fields that can be sorted (no icons), and "Always maintain sort order";
     - `wpQueryFldrSort` / `wpSetFldrSort` with `SORTFASTINFO`: a comparison function, or else the field at `FieldOffset` in the details data;
     - the setup keys `ALWAYSSORT=` and `DEFAULTSORT=`, which are kept in the folder's state;
     - views are sorted as they are filled and when the sort changes; while "always" is on they keep the order for records added later; the Sort menu item sorts once by the chosen field.
5. **Constants.** The values the Reference leaves out are Warpine's own:
   - `SETTINGS_PAGE_REMOVED`;
   - `HIDEBUTTON` / `MINBUTTON` / `DEFAULTBUTTON`;
   - `MINWIN_*`;
   - `WPSETTINGS_UNDO` / `WPSETTINGS_DEFAULT`.

   `SETTINGS_PAGE_NUMBERS` is 1, as in Open Watcom's header.

## Consequences

- Every object has a Settings notebook. Classes add pages as OS/2 classes do, from a dialog resource or a window.
- Unverified (`doc/unverified.md`):
  - the pages' contents and layouts, and the insertion order;
  - applying changes at once, and what Undo and Default restore;
  - the system's button appearance (minimize) and minimize behaviour (to the desktop);
  - "viewer" meaning the desktop;
  - `DEFAULTSORT` counting only the sortable fields, so that 0 is Title, the documented default;
  - one sort per folder rather than one per view, and views sorted when filled even with `ALWAYSSORT=NO`;
  - a page dialog's `WM_INITDLG` arriving after the open returns;
  - the constants' values;
  - the default page size.
- Left for later:
  the other pages (Icon, File, Menu, Session, Association, Include, Background, View), page numbers on the status line (the tabbed look has none), and the Undo / Default buttons of programs' own pages beyond forwarding the command.

## Addendum (2026-12-04): the File pages and Template

- **File pages** (`WPFileSystem`'s `wpAddFile1Page`, `wpAddFile2Page`, `wpAddFile3Page`, the *Workplace Shell Programming Reference*'s methods, added by its `wpAddSettingsPages` after its parent's, so they come before Window and General):
  one "File" tab with three pages, the second and third minor pages under it.
  - **Page 1**: the physical name (read only) and a subject, kept in the `.SUBJECT` EA as `EAT_ASCII`.
  - **Page 2**: last write, last access and creation (`wpQueryLastWrite` …), the file size and the EA size; nothing to change.
  - **Page 3**: comments, kept in `.COMMENTS` as an `EAT_MVMT` of one `EAT_ASCII` entry, and the archived, read-only, hidden and system flags (`wpSetAttr`).
  - Changes are taken as typed or clicked, like the other pages. Undo puts back what the page started with; Default clears the subject and the comments and leaves the flags.
- **Template**: the General page has a Template check box over `OBJSTYLE_TEMPLATE`; Default clears it.
- **Warpine's own (unverified)**:
  the pages' layouts and what goes on which page; the subject's 40-character limit; the dates shown as `YYYY-MM-DD HH:MM:SS`, not in the country's format; `.COMMENTS` written as a one-entry `EAT_MVMT`.
  Not yet: key phrases and history (`.KEYPHRASES`, `.HISTORY`), the General page's icon editing, and "Page n of m".

## Addendum (2026-12-13): a program's Session and Association pages

- **Session page** (`WRP_PAGE_SESSION`, added by `WPProgram`'s `wpAddSettingsPages` below its Program page): two groups of radio buttons.
  - **Session type**:
    OS/2 Presentation Manager program (`PROG_PM`, also shown for `PROG_DEFAULT`), OS/2 window (`PROG_WINDOWABLEVIO`) and OS/2 full screen (`PROG_FULLSCREEN`), the session types Warpine runs; DOS and WIN-OS/2 sessions are not offered.
  - **Start**: as opened, minimized or maximized.
  - Both go through `wpQueryProgDetails` / `wpSetProgDetails`:
    the type is `progt.progc`, the start state `swpInitial.fl` (`SWP_MINIMIZE` / `SWP_MAXIMIZE`), which `WPProgram` keeps as its `MINIMIZED` / `MAXIMIZED` setup flags, so it is saved with the object's state as those keys already were.
    Default sets `PROG_DEFAULT` and the start as opened.
- **Association page** (`WRP_PAGE_ASSOC`, below the Session page):
  "Available types" lists the predefined `.TYPE` values (the table the icons are chosen by, `wrp_wps_known_type`); Add puts the selected one into "Current types", Remove takes the selected one out.
  A name filter typed in "New name filter" goes into "Current names" by its Add (not one holding a comma, the lists' separator, nor one already there); Remove takes one out.
  Each change is written at once as the program's `ASSOCTYPE` / `ASSOCFILTER` lists, comma-separated (`wpSetAssociationType` / `wpSetAssociationFilter`), which `wpQueryAssociatedProgram` reads.
  Default clears both, Undo puts back what the page started with.
- The pages' push buttons send `WM_COMMAND`, which the page passes to its control handling like the radio buttons' `WM_CONTROL`.
- **Warpine's own (unverified)**: the pages' layouts, labels and order; the Program page's help panel for both; `PROG_DEFAULT` shown as PM; a type's own types not offered (only the predefined ones); duplicate entries refused.
- **Not yet**: the DOS and WIN-OS/2 session settings, and `WPProgramFile`. (A data file's own associations: the addendum below.)

## Addendum (2026-12-16): a data file's Menu page and own associations

- The WPS Programming Reference's `wpQueryAssociatedProgram` gives `*pulHowMatched` 0 for a program "associated by a program added to the menu page", the match string then empty; it describes neither the page nor where its programs are kept.
  Warpine gives them its own design:
  - **`wpAddFileMenuPage(hwndNotebook)`**, a `WPFileSystem` method (the Reference's name):
    `SETTINGS_PAGE_REMOVED` there, so a folder has no Menu page; `WPDataFile` overrides it to add `WRP_PAGE_MENU`, called by `WPFileSystem`'s `wpAddSettingsPages` before the File pages, so the page sits below them (pages are inserted first).
  - **The page**:
    "Available programs" lists the program objects stored in the user profile by title (their handles and titles read while each is locked), "Open as" the file's own; Add puts the selected program into the file's own (once, at most `WPMENUID_OPENAS_MAX`), Remove takes the selected one out; each change is saved at once.
    Default empties the list, Undo puts back what the page started with. The File pages' help panel.
  - **Storage**:
    the handles, as a comma-separated list of `0x` and 8 hexadecimal digits, saved with the file's state (`wpSaveString`, class `WPDataFile`, key 1, so in its `WARPINE.WPSTATE` EA).
    As the EA is the file's, the list is read defensively:
    an item that is not at most 8 hexadecimal digits is skipped, a handle that is no longer an object or not a program left out.
  - **Lookups**: `wpQueryAssociatedProgram` gives the first of them that is still a program, before any match by type or name filter; the Open as submenu lists them first, in their order, then the others, each program once.
  - **Packages**: the Shell's name-only lookups for a package's caller (`wrp_wps_programs_by_name`, `QueryOpeners`, ADR-0167 addendum) ignore a file's own associations, as they ignore `.TYPE`: a package may write its own files' EAs.
- **Warpine's own (unverified)**:
  the page's layout, labels, place and help panel; the storage; the order of the Open as submenu; a folder without a Menu page; the page offering program objects only (no menu items of other kinds, no cascades).

## Addendum (2026-12-16, S5): a folder's View, Include and Background pages

- **Methods** (the WPS Programming Reference's):
  `wpSetFldrAttr(Attr, ulView)` / `wpQueryFldrAttr(ulView)`, the views' container attributes, which a folder keeps for its icon view (`OPEN_CONTENTS`) only:
  `CV_ICON` (non-grid), `CV_NAME` (non-flowed) or `CV_NAME | CV_FLOW` (flowed), each with or without `CV_MINI`; any other combination, and any other view, is refused (the tree and details views' attributes are fixed).
  Warp 4's `wpSetFldrBackground(pszImageFileName, ulImageMode, ulScaleFactor, ulBackgroundType, lBackgroundColor)` / `wpQueryFldrBackground(…)`:
  `BACKGROUND_NORMAL_IMAGE` / `_TILED_IMAGE` / `_SCALED_IMAGE`, `BACKGROUND_COLOR_ONLY` / `BACKGROUND_IMAGE`, a colour `0xRRGGBB` or `USE_GLOBAL_COLOR`; the Reference gives the names but not their values, which are Warpine's (0, 1, 2; 0, 1; -1).
  `wpAddFolderView1Page`, `wpAddFolderIncludePage` and `wpAddFolderBackgroundPage` add the pages; `WPFolder`'s `wpAddSettingsPages` puts them, with Sort, above the File pages:
  View, Include, Sort, Background.
- **Setup keys** (the Reference's):
  `ICONVIEW=` (`NONGRID` and `GRIDDED` both the non-grid format, `FLOWED`, `NONFLOWED`, `MINI`, `NORMAL`; `INVISIBLE` not taken) and `BACKGROUND=N,M,S,B,C` (the image, `(none)` for none, `?:\` the boot drive; `N` / `T` / `S`; the scale factor; `I` / `C`; the colour as three numbers, empty for the system's).
- **The pages**:
  View, the format (Non-grid, Flowed, Non-flowed) and the icon size (Normal, Small);
  Include, name patterns separated by commas (`*`, `?`, case ignored) an object's title must match to show in the icon and details views (Warp's Include page edits a `WPFilter`, which Warpine does not have);
  Background, colour only or an image normal / tiled / scaled, the image file, and a colour from PM's sixteen or the system's.
  Each change applies at once to the open icon views; Undo puts back what the page started with, Default the non-grid normal view, every object, the system's colour without an image.
  The Sort page's help panel.
- **Drawing**:
  an icon view's container gets the colour as `PP_BACKGROUNDCOLOR` and, with an image, `CA_OWNERPAINTBACKGROUND`, subclassed for `CM_PAINTBACKGROUND`:
  the bitmap file is read whole through the drives (`DosOpen` / `DosRead`, at most 16 MB;
  the 14-byte file header OS/2 2.0 and Windows share, a 12-, 40- or longer info header, 1, 4, 8 or 24 bits a pel, uncompressed, sides of at most 8192, the bits checked to fit the file) into a bitmap at the first paint;
  normal draws it in the middle, tiled from the top left (an image smaller than 128 pels is first tiled into a bitmap of at least that size in a memory PS, at most 4096 tiles a paint), scaled stretches it to 1 / scale factor of the view (1 to 16) and tiles that.
  Icon positions (`.ICONPOS`) are placed and stored in the non-grid format only.
- **Storage**: with the folder's state (`wpSaveLong` / `wpSaveString`, class `WPFolder`, keys 4 to 10, so in its `WARPINE.WPSTATE` EA); restored values out of range are left at their defaults.
- **Warpine's own (unverified)**:
  the constants' values; the format mapping onto container views (non-grid `CV_ICON`, flowed / non-flowed `CV_NAME`); `GRIDDED` as non-grid; include filters by name only, applying to the icon and details views;
  the background in icon views only; the normal image centred; the scale factor's meaning (the image stretched to 1 / factor and tiled); the colour list; the pages' layouts, order and help panel; the storage keys.

## Addendum (2026-12-16, S6): a sort per view and the sort class

- **Views**: a folder keeps one sort for its icon and tree views and one for its details view.
  `wpQueryFldrSort(ulView)` gives `OPEN_DETAILS`'s or, for any other view, the icon view's `SORTFASTINFO` (one per view, kept with the folder); `wpSetFldrSort(pSortRecord, ulView)` sets `OPEN_CONTENTS`'s, `OPEN_DETAILS`'s or, with 0, both, and refuses any other view (the Programming Reference calls `ulView` reserved for the set call; a program passing 0 gets the old behaviour).
  NULL sorts by the title. `DEFAULTSORT=`, `ALWAYSSORT=` and the Sort page set both.
  Each view's container gets its own sort procedure, as a container passes no `pStorage` when it keeps records sorted.
- **The sort class** (the Reference's `wpQueryFldrSortClass` / `wpSetFldrSortClass`, `WPFileSystem` by default):
  the class whose details fields are the sort fields (any class from `WPObject` down with sortable details; anything else is refused).
  Its fields' offsets are worked out as the details view's are (each class's data after its parents'); objects that are not of the class have no such data and come after those that are.
  Setting it keeps each view's field by its title when the new class has a field of that title, else sorts by the title.
  Each class's sort fields are worked out once and kept (eight classes at once).
- **A field's sort function**: `CLASSFIELDINFO.pfnSort` ("used when the object is doing its own folder sorting") compares the field's values when set:
  the Reference gives `pfnCompare`'s form as `LONG StringCompare(PSZ, PSZ)`, so Warpine calls `pfnSort` as `LONG EXPENTRY (PVOID, PVOID)` with a string field's two strings, or pointers to the two values of other fields, and takes a result below 0 as the first coming first.
  `pfnCompare` (the Include page's criteria) and `pfnOwnerDraw` stay uncalled.
- **Storage**:
  the details view's field under key 11 and the sort class's name under key 12 of class `WPFolder` (a state without key 11 gives the details view the icon views' field); a name that is not a Workplace class known when the folder awakens, or a field out of range, is left at the default.
- **Warpine's own (unverified)**:
  the two sorts (the tree view sharing the icon view's), `ulView` 0 for both and other views refused, `pfnSort`'s arguments and result, objects not of the class last, keeping the field by its title, the storage keys.

