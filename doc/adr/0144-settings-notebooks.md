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
- Left for later: the other pages (Icon, File, Menu, Session, Association, Include, Background, View), page numbers on the status line (the tabbed look has none), and the Undo / Default buttons of programs' own pages beyond forwarding the command.

## Addendum (2026-12-04): the File pages and Template

- **File pages** (`WPFileSystem`'s `wpAddFile1Page`, `wpAddFile2Page`, `wpAddFile3Page`, the *Workplace Shell Programming Reference*'s methods, added by its `wpAddSettingsPages` after its parent's, so they come before Window and General): one "File" tab with three pages, the second and third minor pages under it.
  - **Page 1**: the physical name (read only) and a subject, kept in the `.SUBJECT` EA as `EAT_ASCII`.
  - **Page 2**: last write, last access and creation (`wpQueryLastWrite` …), the file size and the EA size; nothing to change.
  - **Page 3**: comments, kept in `.COMMENTS` as an `EAT_MVMT` of one `EAT_ASCII` entry, and the archived, read-only, hidden and system flags (`wpSetAttr`).
  - Changes are taken as typed or clicked, like the other pages. Undo puts back what the page started with; Default clears the subject and the comments and leaves the flags.
- **Template**: the General page has a Template check box over `OBJSTYLE_TEMPLATE`; Default clears it.
- **Warpine's own (unverified)**: the pages' layouts and what goes on which page; the subject's 40-character limit; the dates shown as `YYYY-MM-DD HH:MM:SS`, not in the country's format; `.COMMENTS` written as a one-entry `EAT_MVMT`. Not yet: key phrases and history (`.KEYPHRASES`, `.HISTORY`), the General page's icon editing, and "Page n of m".
