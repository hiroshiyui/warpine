/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpsint.h - what the SDK's Workplace Shell classes share inside libwps
 * (ADR-0129); not for programs.
 *
 * - The awake objects that have a handle, by handle (wpclsQueryObject
 *   answers from it before it looks in the user profile).
 * - A WPObject's saved values (wpSaveString / Long / Data) as one record,
 *   and back: a storage class keeps the record.
 * - WPAbstract's records in the user profile (Warpine's own format):
 *   application WRP_WPS_APP_OBJECTS, key the handle in eight hex digits,
 *   data a record (WRP_WPS_RECORD_MAGIC, version, class name, saved
 *   values); WRP_WPS_APP_IDS maps an object ID (key) to its handle (four
 *   bytes, little-endian), which WinQueryObject reads; WRP_WPS_APP_PENDING
 *   holds, by handle, setup strings WinCreateObject / WinSetObjectData
 *   queued (ADR-0130): a record without saved values is an object no
 *   process has made yet; WRP_WPS_APP_HANDLES / WRP_WPS_KEY_NEXT holds the
 *   next handle to give; WRP_WPS_APP_LOCATIONS maps a handle (key) to its
 *   folder's handle (four bytes, little-endian; ADR-0130 addendum
 *   2026-12-05). src/loader/wps_setup.rs names the same.
 */
#ifndef WRP_WPSINT_H
#define WRP_WPSINT_H

#define WRP_WPS_APP_OBJECTS  "WrpWPS:Objects"
#define WRP_WPS_APP_IDS      "WrpWPS:ObjectIDs"
#define WRP_WPS_APP_PENDING  "WrpWPS:Pending"
#define WRP_WPS_APP_HANDLES  "WrpWPS:Handles"
#define WRP_WPS_KEY_NEXT     "Next"
/* File objects' handles (the host's WinQueryObject of a path): the name,
 * upper case, to its handle; the handle (%08X) to the name as given. */
#define WRP_WPS_APP_FILE_HANDLES "WrpWPS:FileHandles"
#define WRP_WPS_APP_FILE_PATHS   "WrpWPS:FilePaths"
/* Classes registered with WinRegisterObjectClass: the class name to its
 * DLL's name (a string). */
#define WRP_WPS_APP_CLASSES      "WrpWPS:Classes"
/* The folder each abstract object is in: its handle (%08X) to the
 * folder's handle (four bytes). */
#define WRP_WPS_APP_LOCATIONS    "WrpWPS:Locations"
/* WinReplaceObjectClass's replacements: old class name to new. */
#define WRP_WPS_APP_REPLACEMENTS "WrpWPS:Replacements"
#define WRP_WPS_FIRST_HANDLE 0x00020001UL
/* File objects' handles (WinQueryObject of a path) have this high word. */
#define WRP_WPS_FILE_HANDLE_CLASS 0x0003UL
#define WRP_WPS_RECORD_MAGIC 0x4F505757UL   /* "WWPO" */
#define WRP_WPS_RECORD_VERSION 1UL
/* The largest record read back. */
#define WRP_WPS_MAX_RECORD   ( 1UL << 20 )

/* Warpine's own help library (ADR-0143: assets/help/wphelp.ipf, built into
 * Warpine) and the classes' panels in it; the numbers are Warpine's own. */
#define WRP_WPS_HELP_LIBRARY   "WPHELP.HLP"
#define WRP_WPS_HELP_OBJECT    100UL
#define WRP_WPS_HELP_DATAFILE  110UL
#define WRP_WPS_HELP_FOLDER    120UL
#define WRP_WPS_HELP_DESKTOP   130UL
#define WRP_WPS_HELP_PROGRAM   140UL
/* The Help menus' Using help and Keys help panels (round five). */
#define WRP_WPS_HELP_USING     300UL
#define WRP_WPS_HELP_KEYS      310UL
/* The built-in settings pages' panels (ADR-0144). */
#define WRP_WPS_HELP_PAGE_GENERAL 200UL
#define WRP_WPS_HELP_PAGE_WINDOW  210UL
#define WRP_WPS_HELP_PAGE_PROGRAM 220UL
#define WRP_WPS_HELP_PAGE_SORT    230UL
#define WRP_WPS_HELP_PAGE_FILE    240UL
#define WRP_WPS_HELP_PAGE_DISK    250UL
#define WRP_WPS_HELP_PAGE_PACKAGE 260UL
/* wpclsQueryDefaultHelp's answer: panel `panel` of Warpine's library. */
ULONG     wrp_wps_class_help( ULONG panel, PULONG pid, PSZ library );

/* What the classes show, in the user's language (wptexts.c, ADR-0237).
 * TR( "~Open" ) is that text in the first language it is written in; the
 * English texts are in wptexts.def, and one not listed there, such as a
 * column's title of another class, is given back as it is. The answer
 * stays valid for the process's life. */
PSZ       wrp_wps_text( const char *english );
#define TR( english ) wrp_wps_text( english )
/* An object's title as it is shown (wpdesk.c): one Warpine gave the
 * object is translated, any other is the title itself. */
PSZ       wrp_wps_shown_title( WPObject *obj );
void      wrp_wps_retitle_views( WPObject *obj, const char *old, const char *now );
/* Drives are 1 (A:) to this (Z:). */
#define LAST_DRIVE 26
/* Titles Warpine gives: a drive's, and the folder of a search's results
 * with its place. */
#define WRP_WPS_DRIVE_TITLE "Drive %c"
#define WRP_WPS_FIND_TITLE  "Find results"
#define WRP_WPS_FIND_DIR    "C:\\WARPINE\\FIND"

/* The awake objects with a handle. */
BOOL      wrp_wps_register( HOBJECT h, WPObject *obj, BOOL ready );
/* `obj`'s handle-table entry ready: its state is whole, and a thread
 * waiting for it (wpclsQueryObject) takes it (round four). */
void      wrp_wps_mark_ready( WPObject *obj );
/* The calling thread's ID (an entry's maker, who need not wait for it). */
TID       wrp_wps_this_thread( void );
void      wrp_wps_unregister( WPObject *obj );
/* Lock `obj` if it is still a live object (wpInitData to somDestruct,
 * any class, with a handle or not): TRUE and locked, else FALSE. For a pointer kept
 * across a call, checked and locked
 * in one critical-section step (ADR-0191 rule 8). */
BOOL      wrp_wps_lock_if_awake( WPObject *obj );
/* Give back a lock taken with wrp_wps_lock_if_awake, if the object is
 * still awake: a call in between (a message box, during which the shell's
 * pipe may free it) may have freed it. */
BOOL      wrp_wps_unlock_if_awake( WPObject *obj );
/* A live object's serial (0: not live), never given to another object of
 * the process: kept across a call that may free the object (a pop-up
 * menu, a message box), it finds it again, or nothing, never an object
 * made since at the same address (wrp_wps_lock_serial: locked, or NULL;
 * wrp_wps_unlock_serial: a lock given back if it is still live). */
ULONG     wrp_wps_serial( WPObject *obj );
WPObject *wrp_wps_lock_serial( ULONG serial );
BOOL      wrp_wps_unlock_serial( ULONG serial );
WPObject *wrp_wps_lookup( HOBJECT h );

/* The classes' shared state checked (ADR-0191 rule 8, Enforcement): every
 * awake object and every object a folder lists or a view or settings page
 * keeps is a live SOM object (somIsObj), content lists are linked both
 * ways, and an object's lock count covers the lists holding a lock on it.
 * TRUE, or FALSE with `why` (cb bytes) saying what broke; it takes the
 * critical section (wpfolder.c). Tests call it between their steps. */
BOOL      wrp_wps_check_invariants( char *why, ULONG cb );
/* The checked build of libwps (make -C sdk checked, -DWRP_WPS_CHECKED;
 * ADR-0191 addendum, enforcement part 2): the invariants are checked after
 * every change of a list (wpAddToContent, wpDeleteFromContent, wpFree, an
 * object's teardown; moves go through the first two), and a broken one
 * ends the program with its reason and the call that broke it. Nothing in
 * the ordinary build. */
#ifdef WRP_WPS_CHECKED
void      wrp_wps_checked( const char *where );
#define WRP_WPS_CHECK( where ) wrp_wps_checked( where )
#else
#define WRP_WPS_CHECK( where ) ( (void)0 )
#endif
/* A view's frame whose object was freed while the view ran on another
 * thread (WinDestroyWindow refuses another thread's window): the view
 * forgets the object at once, and this message, posted to the frame, has
 * its own thread destroy it (ADR-0191 rule 8, round three). libwps's own
 * (between Warpine's WM_WRPWINDOWLIST, 0x0FB6, and the application range). */
#define WM_WRPCLOSEVIEW 0x0FB7
/* Orphan view frame `frame` (its object no longer reached) and post it
 * WM_WRPCLOSEVIEW; FALSE when the frame is not one of libwps's views
 * (wpsettings.c). */
BOOL      wrp_wps_close_view_later( HWND frame );
/* Whether `frame` is the Workplace Shell's desktop view (not one libwps
 * subclasses as a view). */
BOOL      wrp_wps_is_desktop_view( HWND frame );
/* A folder view's client forgets its folder (its object freed on another
 * thread): nothing of it is read again (ADR-0191 rule 8). */
void      wrp_wps_forget_view_folder( HWND frame );
/* Whether `obj` is live; the caller is in the critical section. */
BOOL      wrp_wps_live_locked( WPObject *obj );
/* Its parts, called in the critical section: each awake object with a
 * handle (wpobject.c) and each awake file object (wpfsys.c) given to `f`
 * until it returns FALSE (then FALSE); an object's lock count; whether
 * the views' frames and settings pages keep only live objects
 * (wpsettings.c; NULL, or the first that is not). */
BOOL      wrp_wps_each_awake_locked( BOOL ( *f )( WPObject *, void * ), void *arg );
/* Every live object (wpInitData to somDestruct; wpobject.c). */
BOOL      wrp_wps_each_live_locked( BOOL ( *f )( WPObject *, void * ), void *arg );
BOOL      wrp_wps_each_file_locked( BOOL ( *f )( WPObject *, void * ), void *arg );
ULONG     wrp_wps_lock_count( WPObject *obj );
WPObject *wrp_wps_views_dead_locked( void );

/* Mark an object initialized (wpclsNew's last step; an awakened one). */
void      wrp_wps_set_initialized( WPObject *obj );
/* In the critical section, no method called: `obj` no longer in `folder`
 * if that is its folder; one more lock on a listed object (wpobject.c). */
void      wrp_wps_unset_folder_locked( WPObject *obj, WPFolder *folder );
/* FALSE for an object being freed (it is not locked then). */
BOOL      wrp_wps_lock_live_locked( WPObject *obj );
void      wrp_wps_unlock_live_locked( WPObject *obj );
/* Lock holders (ADR-0191 addendum 2026-12-13): the caller's lock handed to
 * a folder listing, a listing's lock given back, the listings' count. */
void      wrp_wps_lock_to_listing_locked( WPObject *obj );
void      wrp_wps_unlock_listed_locked( WPObject *obj );
ULONG     wrp_wps_listed_locks( WPObject *obj );
BOOL      wrp_wps_dying_locked( WPObject *obj );
/* wpFree's first step: waits for other threads' locks, then no look-up
 * hands the object out; FALSE: still held, the free refused. */
BOOL      wrp_wps_free_begin( WPObject *obj );
/* A free refused after wrp_wps_free_begin: the object is found again. */
void      wrp_wps_free_abort( WPObject *obj );
void      wrp_wps_set_folder_locked( WPObject *obj, WPFolder *folder );
WPFolder *wrp_wps_folder_of_locked( WPObject *obj );
/* A dying object out of every live folder's list (wpfolder.c). */
void      wrp_wps_unlist_everywhere( WPObject *obj );

BOOL      wrp_wps_copy_state( WPObject *from, WPObject *to );

/* A record of wpCnrInsertObject: the MINIRECORDCORE, the object, then up
 * to WRP_WPS_DETAILS_MAX bytes of its details data (wpQueryDetailsData),
 * which a details view's columns read. */
#define WRP_WPS_DETAILS_OFFSET ( sizeof( MINIRECORDCORE ) + sizeof( PVOID ) )
#define WRP_WPS_DETAILS_MAX    128
void      wrp_wps_append_fields( PCLASSFIELDINFO *chain, PCLASSFIELDINFO first, PCLASSFIELDINFO last );
/* libwps's own details columns, each thread's copy (round nine S2): a
 * class's wpclsQueryDetailsInfo links them anew, and a program's class
 * appends its own to the last, so a thread linking them never changes a
 * chain another thread walks. NULL when there is no memory for them. */
typedef struct {
    CLASSFIELDINFO object[3];   /* WPObject's: Icon, Title, Class */
    CLASSFIELDINFO file[6];     /* WPFileSystem's: Name, Size, date, time, Type, Attributes */
} WrpThreadFields;
WrpThreadFields *wrp_wps_thread_fields( void );
/* A program's classes link static columns of their own, which every thread
 * asking for them shares: libwps asks, and copies what it was given, one
 * thread at a time. A bounded wait (round fifty-two): a class that itself
 * waits on another thread asking for columns held round eight's lock for
 * ever, so a thread that waited DETAILS_WAIT_MS goes on without it, and
 * after a few such waits the process waits no more. The lock's answer goes
 * to the unlock. wrp_wps_details_size: a class's details data, in bytes. */
BOOL  wrp_wps_lock_details( void );
void  wrp_wps_unlock_details( BOOL locked );
ULONG wrp_wps_details_size( SOMClass *cls );

/* Printing a plain text file (wpprfile.c, round nine S4): the PDF
 * printer's queue (ADR-0202) as a PRINTDEST, `dop` holding its open data;
 * the file at `path` printed on `pd`, the document named `title`. */
#define WRP_WPS_PDF_QUEUE "PDF"
void      wrp_wps_default_printer( PRINTDEST *pd, DEVOPENSTRUC *dop );
BOOL      wrp_wps_print_text( PPRINTDEST pd, const char *path, const char *title );
/* Codepage `cp`'s lead-byte ranges, ended by two zeros (none for UTF-8);
 * the bytes and columns of the character at `s` (wpprfile.c); a title's
 * characters no file name can have made '_' (wpfsys.c). */
#define WRP_WPS_LEAD_BYTES 14
void      wrp_wps_lead_bytes( ULONG cp, UCHAR *lead );
/* Pop-up menu `menu` is shown next: the one this thread showed before goes
 * (nothing else ends it: closed, a pop-up menu is only hidden). */
void      wrp_wps_popup( HWND menu );
ULONG     wrp_wps_setup_char( const char *p, const UCHAR *lead );
ULONG     wrp_wps_character( const char *s, ULONG left, ULONG cp, const UCHAR *lead, LONG *columns );
void      wrp_wps_usable_name( char *name, ULONG cp );
BOOL      wrp_wps_is_plain_name( const char *name );
BOOL      wrp_wps_is_on_its_way( const char *path );
BOOL      wrp_wps_free_name_in( WPFolder *Folder, const char *name, BOOL dir, BOOL sanitize, char *chosen, char *path );
/* The next printed line of `text` (`len` bytes, codepage `cp`), of at most
 * `cols` columns: its bytes into `line` (512 of room), their number into
 * *n, what ended it into *end; the bytes of the text it took. */
#define WRP_WPS_LINE_LAST    0   /* the text's end */
#define WRP_WPS_LINE_END     1   /* a new line */
#define WRP_WPS_LINE_WRAPPED 2   /* the page's width */
#define WRP_WPS_LINE_PAGE    3   /* a form feed */
ULONG     wrp_wps_print_line( const char *text, ULONG len, ULONG cp, LONG cols, char *line, LONG *n, ULONG *end );
BOOL      wrp_wps_print_metafile( PPRINTDEST pd, const char *path, const char *title );

/* The session's desktop folder's path; making a system folder (the
 * desktop too) the first time its ID is asked for (wpdesk.c). */
#define WRP_WPS_DESKTOP_PATH "C:\\Desktop"
WPObject *wrp_wps_make_system_folder( const char *id );

/* A tree view's record: its folder's folders as its children, unless it has
 * some; an expanded record: its children's folders, one level ahead
 * (wpfolder.c). */
void wrp_wps_tree_children( HWND cnr, PMINIRECORDCORE rec );
/* wpfolder.c: obj changed; its folder's open views show it as their
 * Include page's criteria now say (round nine S1). */
void wrp_wps_refilter( WPObject *obj );
/* The object a dragged item stands for (wpobject.c): a DRM_OBJECT item of
 * this process, or a DRM_OS2FILE item's file (awakened: *awoken, the caller
 * unlocks it); NULL for any other item. */
WPObject *wrp_wps_drag_object( PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem, BOOL *awoken );
/* A program's parameters with a dropped file's name (wppgm.c). */
BOOL wrp_wps_drop_params( const char *params, const char *file, char *out, ULONG size );
/* Start program object `prog` with `file` (as if dropped on it); the
 * running program's HAPP, or NULLHANDLE (wppgm.c). */
HAPP wrp_wps_start_with_file( WPObject *prog, const char *file );
/* The program associated with file `name` by name filters alone, its
 * .TYPE ignored (wpdataf.c; ADR-0167 step 3); NULL when none. */
WPObject *wrp_wps_program_by_name( const char *name );
/* Every program associated with file `name` by name filters alone, in
 * order, into `out` (WPMENUID_OPENAS_MAX of them at most, awake and
 * unlocked): their count (wpdataf.c; ADR-0167 addendum). */
ULONG wrp_wps_programs_by_name( const char *name, WPObject **out );

/* The folder menu bar (wpfolder.c, round eight S9): the system-wide
 * setting (the user profile's WrpWPS:Folders MenuBar), and a folder's own,
 * MENUBAR_ON, MENUBAR_OFF or MENUBAR_DEFAULT (the system's). */
BOOL  wrp_wps_folder_menu_bars( void );
BOOL  wrp_wps_set_folder_menu_bars( BOOL on );
ULONG wrp_wps_folder_menu_bar_setting( WPFolder *folder );

/* An abstract object's dragged item names its handle in its container
 * name, this prefix and eight hexadecimal digits (round eight S8):
 * another process awakens it from the user profile; such an item from
 * another process is copied or shadowed, never moved, as the process it
 * came from keeps its own awake copy (wrp_wps_drag_is_foreign). */
#define WRP_WPS_DRAG_HANDLE     "WRPHOBJECT:"
#define WRP_WPS_DRAG_HANDLE_LEN 24
BOOL wrp_wps_drag_is_foreign( PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem );

/* The desktop's archives (wparchive.c, round eight S7): the Archive
 * page's settings, an archive made (the oldest of WRP_WPS_ARCHIVES
 * dropped), the archives' times (1 the newest; their count), and one put
 * back. Exported from WPSCLS.DLL for WPSHELL /DESKTOP. */
#define WRP_WPS_ARCHIVES            3
#define WRP_WPS_ARCHIVE_WHEN        32
#define WRP_WPS_ARCHIVE_TIMEOUT     10      /* seconds the recovery choices wait */
#define WRP_WPS_ARCHIVE_TIMEOUT_MAX 600
void  wrp_wps_archive_settings( BOOL *create, BOOL *recovery, ULONG *timeout );
BOOL  wrp_wps_set_archive_settings( BOOL create, BOOL recovery, ULONG timeout );
ULONG wrp_wps_archive_now( void );
ULONG wrp_wps_archive_list( char when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN] );
ULONG wrp_wps_restore_archive( ULONG n );
/* A data file's own associations (wpdataf.c, round seven S4): the
 * programs added on its Menu page, by handle, in order (at most
 * WPMENUID_OPENAS_MAX), kept with its state (class WPDataFile, key
 * WRP_WPS_KEY_MENU); set saves them. The program objects stored in the
 * user profile (at most `max`), their handles and titles (cut at
 * WRP_WPS_TITLE_SHOWN) taken while each is locked, for the page's list. */
#define WRP_WPS_KEY_MENU    1UL
#define WRP_WPS_TITLE_SHOWN 64
ULONG wrp_wps_menu_programs( WPObject *file, HOBJECT *out );
BOOL  wrp_wps_set_menu_programs( WPObject *file, const HOBJECT *h, ULONG n );
ULONG wrp_wps_all_programs( HOBJECT *handles, char ( *titles )[WRP_WPS_TITLE_SHOWN], ULONG max );
/* The DRAGINFO a view drags from record rec (wpfolder.c): every selected
 * record when rec is selected, else rec alone; NULL if none. */
PDRAGINFO wrp_wps_view_draginfo( HWND cnr, PMINIRECORDCORE rec );
void wrp_wps_tree_expanded( HWND cnr, PMINIRECORDCORE rec );
/* The folder picker of the pop-up menu's Copy, Move and Create shadow
 * (wppick.c): a window that does `action` (WPMENUID_COPY / _MOVE /
 * _CREATESHADOW) with obj into the folder chosen; its frame, or NULLHANDLE. */
#define WRP_WPS_PICKER_CLASS "WrpFolderPicker"
HWND wrp_wps_pick_folder( WPObject *obj, ULONG action );
/* The folder picker for `n` objects at once (a folder's Selected pull-down,
 * round five): one target folder for all of them. */
HWND wrp_wps_pick_folders( WPObject **objs, ULONG n, ULONG action );

/* A folder's Find... (wpfind.c, round six; ADR-0129 addendum): the most
 * objects one search finds; the search of `in` for `pattern` (its
 * sub-folders too with `subfolders`), its results shown as shadows in the
 * "Find results" folder, which is returned (NULL: a pattern that is no
 * name, or no results folder; *found the number of shadows made); the
 * dialog asking for the pattern. */
#define FIND_MAX_RESULTS 4096
WPFolder *wrp_wps_find( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG *found );
WPFolder *wrp_wps_find_within( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG maxFolders,
                               ULONG *found );
HWND      wrp_wps_find_dialog( WPFolder *folder );
/* Every open folder picker of obj closed, as by Cancel (before wpFree). */
void wrp_wps_close_pickers( WPObject *obj );

/* Settings notebooks (wpsettings.c, ADR-0144): the Settings view (its
 * notebook is the client's child WRP_SETTINGS_NOTEBOOK); a page inserted
 * (wpInsertSettingsPage's work); a built-in page added through
 * wpInsertSettingsPage (its id, 0 on failure); the frame flag of the
 * object's minimize or hide button; a view's frame following the object's
 * minimize behaviour. */
#define WRP_SETTINGS_NOTEBOOK 1
#define WRP_PAGE_GENERAL 0UL
#define WRP_PAGE_WINDOW  1UL
#define WRP_PAGE_PROGRAM 2UL
#define WRP_PAGE_SORT    3UL
#define WRP_PAGE_FILE1   4UL
#define WRP_PAGE_FILE2   5UL
#define WRP_PAGE_FILE3   6UL
#define WRP_PAGE_DISK    7UL
#define WRP_PAGE_PACKAGE 8UL
#define WRP_PAGE_SESSION 9UL
#define WRP_PAGE_ASSOC   10UL
#define WRP_PAGE_MENU    11UL
#define WRP_PAGE_VIEW    12UL
#define WRP_PAGE_INCLUDE 13UL
#define WRP_PAGE_BACKGROUND 14UL
#define WRP_PAGE_VIEW2   15UL   /* the tree view's (round eight S3) */
#define WRP_PAGE_VIEW3   16UL   /* the details view's */
#define WRP_PAGE_ARCHIVE 17UL   /* the desktop's (round eight S7) */
#define WRP_PAGE_FOLDERMENU 18UL   /* a folder's Menu page (round eight S9) */
#define WRP_PAGE_KINDS   19
HWND  wrp_wps_open_settings( WPObject *obj );
ULONG wrp_wps_insert_page( WPObject *obj, HWND nb, PPAGEINFO pi );
ULONG wrp_wps_add_page( WPObject *obj, HWND nb, ULONG kind );
ULONG wrp_wps_view_buttons( WPObject *obj );
void  wrp_wps_view_frame( WPObject *obj, HWND frame );
/* Every view frame still naming `obj` (its object freed) forgets it, so no
 * later message reads it (code review, round four: a frame registered by
 * wpRegisterView without a use item kept it). */
void  wrp_wps_forget_view_object( WPObject *obj );
/* A folder's view (wpfolder.c); with `desktop`, the session desktop's
 * icon view, the Workplace Shell's alone (ADR-0190). */
HWND  wrp_wps_open_folder_view( void *folder, ULONG ulView, BOOL desktop );
/* The session's desktop view, once open (wpfolder.c; NULLHANDLE: none). */
HWND  wrp_wps_desktop_view( void );
/* Whether a file-system object is the session's desktop folder (wpdesk.c). */
BOOL  wrp_wps_is_session_desktop( WPObject *obj );
/* A folder's sort (wpfolder.c): the titles (and details-data offsets) of
 * the fields it can sort by, at most `max`; its sort field's index among
 * them and "always maintain"; a new sort, applied to its views and saved. */
#define WRP_WPS_SORT_FIELDS_MAX 16
ULONG wrp_wps_sort_fields( void *folder, PSZ *titles, PULONG offsets, ULONG max );
void  wrp_wps_folder_sort( void *folder, PULONG index, PBOOL always );
BOOL  wrp_wps_set_folder_sort( void *folder, ULONG index, BOOL always );
/* One view's sort (OPEN_CONTENTS: the icon and tree views, OPEN_DETAILS;
 * any other: both, the icon view's given), and the classes the Sort page
 * offers to sort by: WPFileSystem, WPDataFile, WPFolder, the folder's
 * details class and its sort class, each once (round nine S5). */
void  wrp_wps_folder_view_sort( void *folder, ULONG view, PULONG index, PBOOL always );
BOOL  wrp_wps_set_folder_view_sort( void *folder, ULONG view, ULONG index, BOOL always );
#define WRP_WPS_SORT_CLASSES_MAX 5
ULONG wrp_wps_sort_classes( void *folder, SOMClass **out, ULONG max );
/* A folder's include filters (round seven S5): name patterns separated by
 * commas, "" for every object; set refreshes its views and saves them. */
void  wrp_wps_folder_include( void *folder, char *out, ULONG cb );
BOOL  wrp_wps_set_folder_include( void *folder, const char *patterns );
void  wrp_wps_folder_criteria( void *folder, char *out, ULONG cb );
void  wrp_wps_folder_font( void *folder, ULONG ulView, char *out, ULONG cb );
BOOL  wrp_wps_set_folder_font( void *folder, ULONG ulView, const char *font );
ULONG wrp_wps_folder_icon_format( void *folder );
/* A folder's background as it was never set: the system's colour, and
 * for the desktop its default picture (wpfolder.c, ADR-0208). */
void  wrp_wps_default_folder_background( void *folder );
BOOL  wrp_wps_set_folder_criteria( void *folder, const char *text );
/* `name` matches one of `patterns` ("*", "?", case ignored, separated by
 * commas; wpdataf.c). */
BOOL  wrp_wps_name_matches( const char *patterns, const char *name );

/* A file's EA value (SOMMalloc'd, its size at *len; NULL when it has none)
 * and setting one (len 0 removes it); at most WRP_WPS_MAX_EA_VALUE bytes
 * (wpfsys.c). */
#define WRP_WPS_MAX_EA_VALUE 0xFFFF
unsigned char *wrp_wps_read_ea( PSZ path, const char *name, ULONG *len );
BOOL           wrp_wps_write_ea( PSZ path, const char *name, const void *value, ULONG len );
/* The place an object's ICONPOS setup gave, in percent of a view. */
BOOL           wrp_wps_initial_icon_pos( WPObject *obj, PLONG px, PLONG py );
WPObject *wrp_wps_new_shadow( WPObject *of, WPObject *folder, BOOL fLock );

/* The class named `name`: registered in the process already, else loaded
 * from the DLL WinRegisterObjectClass recorded for it (somFindClsInFile);
 * NULL when neither has it (wpabstract.c). */
SOMClass *wrp_wps_find_class( const char *name );
SOMClass *wrp_wps_details_class_of( HWND cnr );

/* The WPDisk of drive `drive` (1 for A:), found by its object ID
 * <WRP_DRIVE_X> or made in `drives`, locked (wpdisk.c); NULL for a drive
 * number out of range. */
WPObject *wrp_wps_disk_object( ULONG drive, WPFolder *drives );
/* Check disk's report of drive `drive` (1 for A:) into `buf`: its space,
 * its directories and files; FALSE when the drive is not there. */
BOOL wrp_wps_disk_report( ULONG drive, char *buf, ULONG cb );
/* The General page's icon file (ICONFILE=): the one the icon came from,
 * "" when none; set, or "" for the class's icon again. */
PSZ  wrp_wps_icon_file( WPObject *obj );
BOOL wrp_wps_set_icon_file( WPObject *obj, const char *file );

/* A folder's menu bar and its pull-downs (wpobject.c): the items of
 * `type` (MENU_FOLDERMENUBAR, or one of the pull-downs) into `menu`. The
 * Selected pull-down's items are the selected objects' commands with
 * WRP_WPS_SELECTED_BASE added, so a view tells them from the folder's. */
#define WRP_WPS_SELECTED_BASE 0x5000UL
/* The session desktop's Shut down item (ADR-0190; Warpine's own id). */
#define WRP_WPS_MENUID_SHUTDOWN 0x4E00UL
/* Session restore (ADR-0199): the user profile's application of the
 * records the session's programs leave at Shut down, and the mark asking
 * them to (src/loader/session_record.rs). */
#define WRP_WPS_SESSION_APP     "WrpWPS:Session"
#define WRP_WPS_SESSION_MARK    "Recording"
#define WRP_WPS_SESSION_ENTRIES 32
/* Shut down's first step (wpfolder.c, also the Task Bar's): the last
 * records gone, the profile marked. */
void wrp_wps_mark_session( void );
/* Shut down's end: WM_QUIT to `frame` once every other program's switch
 * entry is gone, or after 10 s (ADR-0199 addendum). */
#define SHUTDOWN_THREAD_STACK 16384
void wrp_wps_quit_after_programs( HWND frame );
/* Every other program asked to save and close; the whole Shut down, the
 * desktop's and the Task Bar's alike. */
void wrp_wps_close_programs( HWND frame );
void wrp_wps_shut_down( HWND frame );
/* What is asked of a drag's source (wpdrag.c). */
BOOL  wrp_wps_is_rendered_by_source( PDRAGITEM it );
void  wrp_wps_end_conversation( PDRAGITEM it, BOOL is_taken );
BOOL  wrp_wps_ask_to_render( WPFolder *folder, HWND cnr, PDRAGITEM it, USHORT op );
ULONG wrp_wps_ask_to_discard( PDRAGINFO pdi );
BOOL  wrp_wps_prints_itself( PDRAGITEM it );
ULONG wrp_wps_ask_to_print( PDRAGINFO pdi, PDRAGITEM it, PPRINTDEST dest );
/* `obj`, just made in `folder`, put into `cnr` where that is a view of the
 * folder that shows it (wpfolder.c). */
void  wrp_wps_show_in_view( HWND cnr, WPFolder *folder, WPObject *obj );
/* The printer object's title (wpprint.c), translated where it is shown. */
#define WRP_WPS_PRINTER_TITLE "Printer"
/* The Trash Bin (ADR-0192, wptrash.c): an object's Restore, the Trash
 * Bin's Empty Trash Bin (Warpine's own ids). */
#define WRP_WPS_MENUID_RESTORE    0x4E01UL
#define WRP_WPS_MENUID_EMPTYTRASH 0x4E02UL
/* Arrange's choices beside Standard (WPMENUID_ARRANGE): on the grid, and
 * the selected objects only (round five; Warpine's own ids, the
 * container's CMA_ARRANGEGRID and CMA_ARRANGESELECTED). */
#define WRP_WPS_MENUID_ARRANGE_GRID     0x4E03UL
#define WRP_WPS_MENUID_ARRANGE_SELECTED 0x4E04UL
BOOL  wrp_wps_in_trash( WPObject *obj );
BOOL  wrp_wps_trash_object( WPObject *obj );
void  wrp_wps_trash_forget( WPObject *obj );
BOOL  wrp_wps_add_content_locked( WPFolder *folder, WPObject *obj );
BOOL  wrp_wps_restore_object( WPObject *obj );
BOOL  wrp_wps_delete_from_menu( WPObject *obj, HWND owner );
BOOL wrp_wps_folder_menu( HWND menu, ULONG type );

/* A stored object awakened from the user profile (wpabstract.c); NULL
 * when there is none, or its class is not registered. */
WPObject *wrp_wps_awaken( HOBJECT h );

/* The folder a stored object is in recorded in the user profile (NULL or
 * a folder without a handle: none); nothing for another object. */
void      wrp_wps_set_location( WPObject *obj, WPFolder *folder );

/* The stored objects recorded in `folder`, awakened and added to its
 * contents (wpPopulate). */
void      wrp_wps_add_located( WPFolder *folder );
/* `obj` listed in `folder` and in no other folder, its folder recorded, in
 * one critical section (`locked`: the listing keeps the caller's lock);
 * FALSE when listed there already or no longer live. */
BOOL      wrp_wps_move_content( WPFolder *folder, WPObject *obj, BOOL locked );
/* TRUE when the view `hwnd` is in (a frame, its client or a page) has lost
 * its object to another thread's wpFree: nothing of the object may be
 * asked (ADR-0191 rule 8). */
BOOL      wrp_wps_view_orphaned( HWND hwnd );

/* What WinSetObjectData queued for an awake stored object, applied
 * (wpSetup) and saved; nothing for another object. */
void      wrp_wps_apply_pending( WPObject *obj );

/* A record of the object (WRP_WPS_RECORD_MAGIC, version, class name, its
 * saved values), SOMMalloc'd, its size at *size; NULL when it cannot be
 * made or is larger than WRP_WPS_MAX_RECORD. */
unsigned char *wrp_wps_record_make( WPObject *obj, ULONG *size );
/* A record's class name (into name, WP_MAX_TITLE bytes) and its saved
 * values' part; FALSE when the record is not well formed. */
BOOL wrp_wps_record_parse( const unsigned char *rec, ULONG size, char *name,
                           const unsigned char **part, ULONG *part_len );

/* Whether the record is a later Warpine's: not read, and never written over
 * (ADR-0252). */
BOOL wrp_wps_record_is_newer( const unsigned char *rec, ULONG size );

/* The bytes the object's saved values take as a record's part; written
 * to buf only when cap is enough. */
ULONG wrp_wps_store_write( WPObject *obj, unsigned char *buf, ULONG cap );
/* The saved values from a record's part (len bytes) put back; FALSE
 * when the part is not well formed. */
BOOL  wrp_wps_store_read( WPObject *obj, const unsigned char *buf, ULONG len );

/* Icons from Warpine's icon library (ADR-0164). */
/* Icon `name` (a Breeze name) of the library, through WrpLoadIcon, made
 * once per process and kept (never destroyed: at most WRP_WPS_MAX_ICONS
 * names); the system pointer `sptr` when the library lacks it. */
#define WRP_WPS_MAX_ICONS 64
HPOINTER    wrp_wps_library_icon( const char *name, ULONG sptr );
/* The icon set on the object itself (wpSetIcon, ICONFILE …), NULLHANDLE
 * when it has none and shows its class's. */
HPOINTER    wrp_wps_own_icon( WPObject *obj );
/* The library icon of a file named `name`, by its extension; NULL for an
 * extension the table does not know (Warpine's table, unverified). */
const char *wrp_wps_file_icon_name( const char *name );
/* The icon name of the first predefined type among `types` (.TYPE's
 * values, '\n' between them), or NULL. */
const char *wrp_wps_type_icon_name( const char *types );
/* The predefined .TYPE values, the i-th (NULL past the last). */
const char *wrp_wps_known_type( ULONG i );

/* Warpine Application Packages (ADR-0165, step 5). */
/* Whether `file` names a package: its extension is .WAP. */
BOOL        wrp_wps_is_package( const char *file );
/* Package `file`'s icon: the library icon or icon file its manifest names
 * (WrpLoadPackageIcon), made once per package path and kept (at most
 * WRP_WPS_MAX_ICONS packages); NULLHANDLE for a package without one, or a
 * file that is no package. */
HPOINTER    wrp_wps_package_icon( const char *file );
/* A program file's own icon (its first icon resource, WrpLoadModuleIcon),
 * read once per process and kept: WRP_WPS_MAX_PROGRAMS programs, at most
 * WRP_WPS_MAX_PROGRAM_ICONS of them with their icons (the others show the
 * class's or type's); NULLHANDLE for a file that is not a program (.EXE)
 * or has none. */
#define WRP_WPS_MAX_PROGRAMS      4096
#define WRP_WPS_MAX_PROGRAM_ICONS 1024
HPOINTER    wrp_wps_program_icon( const char *file );
/* Start package `file` (WinStartApp runs its program); its HAPP. */
HAPP        wrp_wps_start_package( const char *file );

#endif
