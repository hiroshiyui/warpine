/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpsettings.c - Settings notebooks (ADR-0144): the Settings view
 * (OPEN_SETTINGS), wpInsertSettingsPage's work, the built-in pages, and the
 * frame-control button and minimize behaviour of the objects' views.
 *
 * - The view: a frame whose client holds a WC_NOTEBOOK in the Warp 4 look
 *   (BKS_TABBEDDIALOG) with three notebook buttons, Undo, Default and Help
 *   (WPSETTINGS_*: their WM_COMMAND goes to the top page). The page area
 *   has the class's settings page size (wpclsQuerySettingsPageSize).
 * - Every page inserted is subclassed so that Help shows its help panel
 *   (PAGEINFO's idDefaultHelpPanel, else the object's default help).
 * - The built-in pages (General, Window, Program, Sort, File's three, and
 *   a disk's Details) are windows of
 *   class WRP_PAGE_CLASS with Warpine's own layouts; each change is applied
 *   at once; Undo puts back the values the page had when it was made,
 *   Default the class's.
 *
 * TODO(unverified): the layouts, the order, applying at once, what Undo and
 * Default restore.
 */
#define INCL_WIN
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wpobject.h>
#include <wpfsys.h>
#include <wpfolder.h>
#include <wpabstract.h>
#include <wppgm.h>
#include <wpdisk.h>
#include "wpsint.h"

/* The view's client: its window words hold the object. */
#define VIEW_CLASS        "WrpSettingsView"
#define QW_VIEW_OBJ       0
#define VIEW_WORDS        4
#define VIEW_TITLE        "Settings"
/* A size the notebook is first given, to measure its page area's margins. */
#define MEASURE_CX        640
#define MEASURE_CY        480

/* The built-in pages: their window class, window words (the page's data)
 * and layout (pels, from the bottom left). */
#define PAGE_CLASS        "WrpSettingsPage"
#define QW_PAGE_DATA      0
#define PAGE_WORDS        4
#define MARGIN            8
#define ROW_CY            22
#define LABEL_CY          18
#define GROUP_GAP         6
#define ICON_CX           40
/* The General page's Find... button. */
#define FIND_CX           80
/* The longest text a built-in page keeps for Undo, its NUL included. */
#define PAGE_TEXT_MAX     512

/* The controls' IDs. */
#define ID_GEN_TITLE      100
#define ID_GEN_TEMPLATE   101
#define ID_GEN_PACKAGE    102
#define ID_GEN_ICONFILE   103
#define ID_GEN_FIND       104
/* Where the Workplace Shell records which package made an object
 * (ADR-0170: apps/wpshell, by object ID). */
#define OWNERS_APP        "WrpWPS:Owners"
#define ID_WIN_HIDEBTN    200
#define ID_WIN_MINBTN     201
#define ID_WIN_MINHIDE    202
#define ID_WIN_MINVIEWER  203
#define ID_WIN_MINDESKTOP 204
#define ID_WIN_EXISTING   205
#define ID_WIN_NEW        206
#define ID_PGM_EXE        300
#define ID_PGM_PARAMS     301
#define ID_PGM_DIR        302
#define ID_PGM_LANGUAGE   303
#define ID_SORT_LIST      400
#define ID_SORT_ALWAYS    401
/* The class sorted by, and the views a choice sorts (round nine S5). */
#define ID_SORT_CLASS     402
#define ID_SORT_VIEW_ICON 403
#define ID_SORT_VIEW_DETAILS 404
#define ID_SORT_VIEW_BOTH 405
/* The Sort page's value[]: the icon view's field, "always", the details
 * view's field; text[0] the sort class's name. */
#define SORT_DETAILS      2
#define ID_FILE_NAME      500
#define ID_FILE_SUBJECT   501
#define ID_FILE_WRITTEN   510
#define ID_FILE_ACCESSED  511
#define ID_FILE_CREATED   512
#define ID_FILE_SIZE      513
#define ID_FILE_EASIZE    514
#define ID_FILE_COMMENTS  520
#define ID_FILE_ARCHIVED  521
#define ID_DISK_DRIVE     600
#define ID_DISK_FS        601
#define ID_DISK_LABEL     602
#define ID_DISK_TOTAL     603
#define ID_DISK_FREE      604
#define ID_FILE_READONLY  522
#define ID_FILE_HIDDEN    523
#define ID_PKG_ID         530
#define ID_PKG_VERSION    531
#define ID_PKG_PROGRAM    532
#define ID_PKG_SIGNER     533
#define ID_PKG_SIGNER2    534
/* How much of a fingerprint one line of the page holds: five groups. */
#define PKG_SIGNER_LINE   24
#define ID_FILE_SYSTEM    524
#define ID_FILE_KEYS      525
/* File 3's value[]: its key phrases are only shown (key_phrases). */
#define KEYS_KEPT         2
#define ID_FILE_HISTORY   526
/* A new .HISTORY entry and its Add button (round nine S5). */
#define ID_FILE_HISTORY_NEW 527
#define ID_FILE_HISTORY_ADD 528
#define HISTORY_ADD_CX    64
/* The Session page (round six): the session type and the start state. */
#define ID_SES_PM         700
#define ID_SES_WINDOW     701
#define ID_SES_FULL       702
#define ID_SES_NORMAL     710
#define ID_SES_MIN        711
#define ID_SES_MAX        712
/* The Association page: the types available and the program's, the
 * name filter typed and the program's filters. */
#define ID_ASC_ALL        800
#define ID_ASC_TYPES      801
#define ID_ASC_TYPE_ADD   802
#define ID_ASC_TYPE_DEL   803
#define ID_ASC_FILTER     804
#define ID_ASC_FILTERS    805
#define ID_ASC_FILTER_ADD 806
#define ID_ASC_FILTER_DEL 807
#define ID_MENU_ALL       900
#define ID_MENU_OWN       901
#define ID_MENU_ADD       902
#define ID_MENU_DEL       903
/* A folder's View, Include and Background pages (round seven S5). */
#define ID_VIEW_ICON      1000
#define ID_VIEW_FLOWED    1001
#define ID_VIEW_NAME      1002
#define ID_VIEW_NORMAL    1003
#define ID_VIEW_SMALL     1004
#define ID_VIEW_HIDDEN    1005
/* A font name's longest (wpfolder.c's FONT_NAME_MAX less its NUL). */
#define FONT_ENTRY_MAX    63
#define ID_VIEW_FONT      1006
#define ID_TREE_LINES     1010
#define ID_TREE_NOLINES   1011
#define ID_TREE_NORMAL    1012
#define ID_TREE_SMALL     1013
#define ID_TREE_HIDDEN    1014
#define ID_TREE_FONT      1015
#define ID_DET_NORMAL     1020
#define ID_DET_SMALL      1021
#define ID_DET_FONT       1022
#define ID_INC_NAMES      1100
#define ID_INC_CRITERIA   1101
#define ID_BG_NONE        1200
#define ID_BG_NORMAL      1201
#define ID_BG_TILED       1202
#define ID_BG_SCALED      1203
#define ID_BG_FILE        1204
#define ID_BG_COLORS      1205
#define ID_BG_FILLED      1206   /* after the others: Warpine's own mode */
/* The desktop's Archive page (round eight S7): its two choices, the
 * recovery choices' wait, and a line for each archive kept. */
#define ID_ARC_CREATE     1300
#define ID_ARC_RECOVERY   1301
#define ID_ARC_TIMEOUT    1302
#define ID_ARC_LIST       1303   /* ... + WRP_WPS_ARCHIVES - 1 */
/* A folder's Menu page (round eight S9): its menu bar, and every
 * folder's. */
#define ID_FMENU_SYSTEM   1400
#define ID_FMENU_ON       1401
#define ID_FMENU_OFF      1402
#define ID_FMENU_ALL      1403
/* The most programs the Menu page offers. */
#define MENU_ALL_MAX      256
/* Undo keeps the Menu page's handles in a page text. */
typedef char menu_undo_fits[PAGE_TEXT_MAX >= WPMENUID_OPENAS_MAX * sizeof( HOBJECT ) ? 1 : -1];
/* A list's height on the Association page, in rows. */
#define ASSOC_LIST_ROWS   4
/* The longest subject (TODO(unverified): Warpine's bound). */
#define SUBJECT_MAX       40
/* Key phrases in the File page's entry, separated by this; the history's
 * list box shows these many rows. */
#define KEY_SEPARATOR     ';'
#define HISTORY_ROWS      3
/* At most these many entries of a multi-value EA are read or written. */
#define EA_ENTRIES_MAX    64

/* The notebook's own buttons. */
#define BUTTONS           3

/* WinDrawPointer's plain drawing (DP_NORMAL). */
#define DRAW_NORMAL       0

static const NOTEBOOKBUTTON buttons[BUTTONS] = {
    { "Undo",    WPSETTINGS_UNDO,    NULLHANDLE, 0 },
    { "Default", WPSETTINGS_DEFAULT, NULLHANDLE, 0 },
    { "Help",    WPSETTINGS_HELP,    NULLHANDLE, 0 },
};

/* The built-in pages: tab text and help panel (WPHELP.HLP). */
static const struct { PSZ name; ULONG help; } kinds[WRP_PAGE_KINDS] = {
    { "General", WRP_WPS_HELP_PAGE_GENERAL },
    { "Window",  WRP_WPS_HELP_PAGE_WINDOW },
    { "Program", WRP_WPS_HELP_PAGE_PROGRAM },
    { "Sort",    WRP_WPS_HELP_PAGE_SORT },
    { "File",    WRP_WPS_HELP_PAGE_FILE },
    { NULL,      WRP_WPS_HELP_PAGE_FILE },   /* File's pages 2 and 3: */
    { NULL,      WRP_WPS_HELP_PAGE_FILE },   /* minor, under its tab */
    { "Details", WRP_WPS_HELP_PAGE_DISK },
    { "Package", WRP_WPS_HELP_PAGE_PACKAGE },
    /* A program's Session and Association pages (round six): the Program
     * page's panel, which tells of them (Warpine's choice). */
    { "Session", WRP_WPS_HELP_PAGE_PROGRAM },
    { "Association", WRP_WPS_HELP_PAGE_PROGRAM },
    /* A data file's Menu page (round seven S4): the File pages' panel
     * (Warpine's choice). */
    { "Menu", WRP_WPS_HELP_PAGE_FILE },
    /* A folder's View, Include and Background pages (round seven S5): the
     * Sort page's panel (Warpine's choice). */
    { "View", WRP_WPS_HELP_PAGE_SORT },
    { "Include", WRP_WPS_HELP_PAGE_SORT },
    { "Background", WRP_WPS_HELP_PAGE_SORT },
    /* The tree and details views' View pages, minor under its tab. */
    { NULL, WRP_WPS_HELP_PAGE_SORT },
    { NULL, WRP_WPS_HELP_PAGE_SORT },
    /* The desktop's Archive page: the General page's panel (Warpine's
     * choice). */
    { "Archive", WRP_WPS_HELP_PAGE_GENERAL },
    /* A folder's Menu page: the Sort page's panel, as its other pages. */
    { "Menu", WRP_WPS_HELP_PAGE_SORT },
};

/* The Background page's colours after "System colour": PM's sixteen
 * (CLR_WHITE … CLR_PALEGRAY), by name, as 0xRRGGBB. */
static const struct { PSZ name; LONG rgb; } bg_colors[] = {
    { "White", 0xFFFFFF },      { "Black", 0x000000 },      { "Blue", 0x0000FF },     { "Red", 0xFF0000 },
    { "Pink", 0xFF00FF },       { "Green", 0x00FF00 },      { "Cyan", 0x00FFFF },     { "Yellow", 0xFFFF00 },
    { "Dark gray", 0x808080 },  { "Dark blue", 0x000080 },  { "Dark red", 0x800000 }, { "Dark pink", 0x800080 },
    { "Dark green", 0x008000 }, { "Dark cyan", 0x008080 },  { "Brown", 0x808000 },    { "Pale gray", 0xCCCCCC },
};
#define BG_COLORS ( sizeof( bg_colors ) / sizeof( bg_colors[0] ) )

/* ---- The views' frames: button appearance and minimize behaviour ---- */

typedef struct WrpViewFrame {
    struct WrpViewFrame *next;
    HWND                 frame;
    PFNWP                old;
    WPObject            *obj;
} WrpViewFrame;
static WrpViewFrame *view_frames;

ULONG wrp_wps_view_buttons( WPObject *obj )
{
    ULONG b = _wpQueryButtonAppearance( obj );
    if( b == DEFAULTBUTTON ) b = _wpclsQueryButtonAppearance( _WPObject );
    return( b == HIDEBUTTON ? FCF_HIDEBUTTON : FCF_MINBUTTON );
}

/* A view minimized under MINWIN_HIDDEN hides instead (its object's
 * setting when the command comes). */
static MRESULT EXPENTRY view_frame_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WrpViewFrame **link, *f;
    PFNWP          old;
    WPObject      *obj;
    ULONG          serial = 0;
    MRESULT        r;
    /* The list is shared by the process's threads: read and changed in a
     * critical section. */
    DosEnterCritSec();
    link = &view_frames;
    while( *link && ( *link )->frame != hwnd ) link = &( *link )->next;
    f = *link;
    if( f && msg == WM_DESTROY ) *link = f->next;
    old = f ? f->old : 0;
    obj = f ? f->obj : 0;
    if( obj && msg != WM_DESTROY ) serial = wrp_wps_serial( obj );
    DosExitCritSec();
    if( !f ) return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
    /* Its object locked while the message is handled, so another thread's
     * wpFree waits for it; one freed or being freed meanwhile is an
     * orphan's (ADR-0191 addendum 2026-12-13). */
    if( serial && !wrp_wps_lock_serial( serial ) ) { obj = 0; serial = 0; }
    /* Its object freed on another thread: the frame goes, on its own
     * thread (wrp_wps_close_view_later). */
    if( msg == WM_WRPCLOSEVIEW && !obj ) {
        WinDestroyWindow( hwnd );
        return( 0 );
    }
    if( msg == WM_DESTROY ) SOMFree( f );
    else if( !obj ) {
        /* An orphan: nothing of its object is asked. */
    } else if( msg == WM_SYSCOMMAND && SHORT1FROMMP( mp1 ) == SC_MINIMIZE && _wpQueryMinWindow( obj ) == MINWIN_HIDDEN ) {
        mp1 = MPFROMSHORT( SC_HIDE );
    }
    r = old( hwnd, msg, mp1, mp2 );
    if( serial ) wrp_wps_unlock_serial( serial );
    return( r );
}

void wrp_wps_view_frame( WPObject *obj, HWND frame )
{
    WrpViewFrame *f = (WrpViewFrame *)SOMMalloc( sizeof( *f ) ), *g;
    PFNWP         old;
    if( !f ) return;
    f->frame = frame;
    f->obj = obj;
    /* Once only (wpRegisterView reaches every view, libwps's own too),
     * checked and listed in one critical section, so two threads cannot
     * both subclass it (code review, round four: the second's "old"
     * procedure would have been view_frame_proc itself). Listed with the
     * procedure it has now, which the subclass replaces. */
    DosEnterCritSec();
    for( g = view_frames; g && g->frame != frame; g = g->next ) ;
    if( !g ) {
        f->old = (PFNWP)WinQueryWindowPtr( frame, QWP_PFNWP );
        f->next = view_frames;
        view_frames = f;
    }
    DosExitCritSec();
    if( g ) {
        SOMFree( f );
        return;
    }
    old = WinSubclassWindow( frame, view_frame_proc );
    DosEnterCritSec();
    if( old ) f->old = old;
    DosExitCritSec();
    if( !old ) {
        /* Not subclassed: unlisted (WM_DESTROY never reaches us to free it). */
        WrpViewFrame **link;
        DosEnterCritSec();
        for( link = &view_frames; *link && *link != f; link = &( *link )->next ) ;
        if( *link ) *link = f->next;
        DosExitCritSec();
        SOMFree( f );
    }
}

void wrp_wps_forget_view_object( WPObject *obj )
{
    WrpViewFrame *f;
    DosEnterCritSec();
    for( f = view_frames; f; f = f->next ) if( f->obj == obj ) f->obj = 0;
    DosExitCritSec();
}

/* How far up from a page to its view's frame (page, notebook, client,
 * frame), with room to spare. */
#define VIEW_DEPTH 8

BOOL wrp_wps_view_orphaned( HWND hwnd )
{
    HWND          w;
    WrpViewFrame *f = 0;
    BOOL          orphan = FALSE;
    int           depth;
    for( w = hwnd, depth = 0; w && depth < VIEW_DEPTH && !f; w = WinQueryWindow( w, QW_PARENT ), depth++ ) {
        DosEnterCritSec();
        for( f = view_frames; f && f->frame != w; f = f->next ) ;
        if( f ) orphan = !f->obj;
        DosExitCritSec();
    }
    return( orphan );
}

BOOL wrp_wps_close_view_later( HWND frame )
{
    WrpViewFrame *f;
    BOOL          found = FALSE;
    DosEnterCritSec();
    for( f = view_frames; f && !found; f = f->next ) {
        if( f->frame == frame ) {
            f->obj = 0;
            found = TRUE;
        }
    }
    DosExitCritSec();
    if( found ) {
        /* A folder view's client lets go of the folder at once. */
        wrp_wps_forget_view_folder( frame );
        WinPostMsg( frame, WM_WRPCLOSEVIEW, 0, 0 );
    }
    return( found );
}

/* ---- Pages: Help ---- */
/* (wrp_wps_views_dead_locked, after the page list below.) */

typedef struct WrpPageHelp {
    struct WrpPageHelp *next;
    HWND                page;
    PFNWP               old;
    WPObject           *obj;
    ULONG               panel;
    char                library[CCHMAXPATH];
} WrpPageHelp;
static WrpPageHelp *page_helps;

/* The page's panel, in its library (else the object's); without a panel,
 * the object's default help. */
static void page_help( WrpPageHelp *p )
{
    ULONG panel;
    char  lib[CCHMAXPATH];
    if( !_wpQueryDefaultHelp( p->obj, &panel, lib ) ) lib[0] = '\0';
    if( p->panel ) {
        panel = p->panel;
        if( p->library[0] ) strcpy( lib, p->library );
    }
    _wpDisplayHelp( p->obj, panel, lib );
}

static MRESULT EXPENTRY page_help_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WrpPageHelp **link, *p;
    PFNWP         old;
    DosEnterCritSec();
    link = &page_helps;
    while( *link && ( *link )->page != hwnd ) link = &( *link )->next;
    p = *link;
    if( p && msg == WM_DESTROY ) *link = p->next;
    DosExitCritSec();
    if( !p ) return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
    old = p->old;
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == WPSETTINGS_HELP ) {
        /* None for a view whose object another thread freed. */
        if( !wrp_wps_view_orphaned( hwnd ) ) page_help( p );
        return( 0 );
    }
    if( msg == WM_DESTROY ) SOMFree( p );
    return( old( hwnd, msg, mp1, mp2 ) );
}

static void remember_help( WPObject *obj, HWND page, ULONG panel, PSZ library )
{
    WrpPageHelp *p = (WrpPageHelp *)SOMMalloc( sizeof( *p ) );
    if( !p ) return;
    memset( p, 0, sizeof( *p ) );
    p->page = page;
    p->obj = obj;
    p->panel = panel;
    if( library && strlen( library ) < sizeof( p->library ) ) strcpy( p->library, library );
    if( !( p->old = WinSubclassWindow( page, page_help_proc ) ) ) {
        SOMFree( p );
        return;
    }
    DosEnterCritSec();
    p->next = page_helps;
    page_helps = p;
    DosExitCritSec();
}

WPObject *wrp_wps_views_dead_locked( void )
{
    WrpViewFrame *f;
    WrpPageHelp  *p;
    /* An orphan (obj 0, its object freed, its frame about to go) is not one. */
    for( f = view_frames; f; f = f->next ) if( f->obj && !somIsObj( f->obj ) ) return( f->obj );
    for( p = page_helps; p; p = p->next ) if( !somIsObj( p->obj ) ) return( p->obj );
    return( NULL );
}

/* Page numbers (PAGEINFO's SETTINGS_PAGE_NUMBERS, the Reference): each
 * page of a section with minor pages that asked for them shows "Page n of
 * m" on its status line; a section of one page shows none. Sections start
 * at major pages; counted again after each insertion. */
#define NUMBERED_PAGES_MAX 64

static void number_pages( HWND nb )
{
    ULONG  ids[NUMBERED_PAGES_MAX], id;
    USHORT styles[NUMBERED_PAGES_MAX];
    int    n = 0, i, start, end;
    char   text[64];
    id = (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGEID, 0, MPFROM2SHORT( BKA_FIRST, 0 ) ) );
    while( id && n < NUMBERED_PAGES_MAX ) {
        ids[n] = id;
        styles[n++] = (USHORT)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGESTYLE, MPFROMLONG( id ), 0 ) );
        id = (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGEID, MPFROMLONG( id ), MPFROM2SHORT( BKA_NEXT, 0 ) ) );
    }
    for( start = 0; start < n; start = end ) {
        for( end = start + 1; end < n && !( styles[end] & BKA_MAJOR ); end++ );
        for( i = start; i < end; i++ ) {
            if( !( styles[i] & BKA_STATUSTEXTON ) ) continue;
            if( end - start > 1 ) snprintf( text, sizeof( text ), TR( "Page %d of %d" ), i - start + 1, end - start );
            else text[0] = '\0';
            WinSendMsg( nb, BKM_SETSTATUSLINETEXT, MPFROMLONG( ids[i] ), MPFROMP( text ) );
        }
    }
}

ULONG wrp_wps_insert_page( WPObject *obj, HWND nb, PPAGEINFO pi )
{
    USHORT how = BKA_FIRST, style;
    ULONG  near = 0, id;
    HWND   page;
    if( !nb || !pi ) return( 0 );
    if( pi->usPageInsertFlags & BKA_LAST ) how = BKA_LAST;
    else if( pi->usPageInsertFlags & ( BKA_NEXT | BKA_PREV ) ) {
        how = (USHORT)( pi->usPageInsertFlags & ( BKA_NEXT | BKA_PREV ) );
        near = pi->ulPageInsertId;
    }
    /* A page without a tab of its own gets a major one (the tabbed look
     * shows only those). */
    style = pi->usPageStyleFlags;
    if( !( style & ( BKA_MAJOR | BKA_MINOR ) ) ) style |= BKA_MAJOR;
    if( pi->usSettingsFlags & SETTINGS_PAGE_NUMBERS ) style |= BKA_STATUSTEXTON;
    if( !( id = (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_INSERTPAGE, MPFROMLONG( near ), MPFROM2SHORT( style, how ) ) ) ) ) return( 0 );
    page = pi->hwndPage;
    if( !page && pi->dlgid ) page = WinLoadDlg( nb, nb, pi->pfnwp, (HMODULE)pi->resid, pi->dlgid, pi->pCreateParams );
    if( !page ) {
        WinSendMsg( nb, BKM_DELETEPAGE, MPFROMLONG( id ), MPFROMSHORT( BKA_SINGLE ) );
        return( 0 );
    }
    WinSendMsg( nb, BKM_SETPAGEWINDOWHWND, MPFROMLONG( id ), MPFROMHWND( page ) );
    if( pi->pszName ) WinSendMsg( nb, BKM_SETTABTEXT, MPFROMLONG( id ), MPFROMP( pi->pszName ) );
    remember_help( obj, page, pi->idDefaultHelpPanel, pi->pszHelpLibraryName );
    number_pages( nb );
    return( id );
}

/* ---- The built-in pages ---- */

typedef struct WrpPage {
    WPObject *obj;
    ULONG     kind;
    char      text[4][PAGE_TEXT_MAX];   /* Undo's texts */
    ULONG     value[3];                 /* Undo's values */
} WrpPage;

static HWND control( HWND page, PSZ cls, PSZ text, ULONG style, LONG x, LONG y, LONG cx, LONG cy, ULONG id )
{
    return( WinCreateWindow( page, cls, text, WS_VISIBLE | style, x, y, cx, cy, page, HWND_TOP, id, NULL, NULL ) );
}

static void entry( HWND page, LONG *y, LONG cx, PSZ label, ULONG id, ULONG limit )
{
    HWND e;
    *y -= LABEL_CY;
    control( page, WC_STATIC, TR( label ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, *y, cx - 2 * MARGIN, LABEL_CY, 0 );
    *y -= ROW_CY;
    e = control( page, WC_ENTRYFIELD, "", ES_MARGIN | ES_AUTOSCROLL, MARGIN, *y, cx - 2 * MARGIN, ROW_CY, id );
    WinSendMsg( e, EM_SETTEXTLIMIT, MPFROMSHORT( limit ), 0 );
    *y -= GROUP_GAP;
}

static void radio( HWND page, LONG *y, LONG cx, PSZ text, ULONG id )
{
    *y -= ROW_CY;
    control( page, WC_BUTTON, TR( text ), BS_RADIOBUTTON, 2 * MARGIN, *y, cx - 4 * MARGIN, ROW_CY, id );
}

/* Where a group box starts: its top, with *y lowered past the band its
 * title takes (the group box erases that band, so the first row goes
 * below it). */
static LONG group_start( LONG *y )
{
    LONG top = *y;
    *y -= LABEL_CY;
    return( top );
}

/* A group box around the rows from `top` down to *y. */
static void group( HWND page, LONG top, LONG *y, LONG cx, PSZ title )
{
    *y -= MARGIN / 2;
    control( page, WC_STATIC, TR( title ), SS_GROUPBOX, MARGIN / 2, *y, cx - MARGIN, top - *y, 0 );
    *y -= GROUP_GAP;
}

static void check( HWND page, ULONG id, BOOL on )
{
    WinSendDlgItemMsg( page, id, BM_SETCHECK, MPFROMSHORT( on ), 0 );
}

/* The Window page's buttons from the object's values (the system's in
 * place of the defaults). */
static void window_checks( HWND page, WPObject *obj )
{
    ULONG b = _wpQueryButtonAppearance( obj ), m = _wpQueryMinWindow( obj );
    if( b == DEFAULTBUTTON ) b = _wpclsQueryButtonAppearance( _WPObject );
    if( m == MINWIN_DEFAULT ) m = MINWIN_DESKTOP;
    check( page, ID_WIN_HIDEBTN, b == HIDEBUTTON );
    check( page, ID_WIN_MINBTN, b != HIDEBUTTON );
    check( page, ID_WIN_MINHIDE, m == MINWIN_HIDDEN );
    check( page, ID_WIN_MINVIEWER, m == MINWIN_VIEWER );
    check( page, ID_WIN_MINDESKTOP, m == MINWIN_DESKTOP );
    check( page, ID_WIN_EXISTING, _wpQueryConcurrentView( obj ) != CCVIEW_ON );
    check( page, ID_WIN_NEW, _wpQueryConcurrentView( obj ) == CCVIEW_ON );
}

/* The program's details, SOMMalloc'd (NULL when there are none). */
static PPROGDETAILS prog_details( WPProgram *pgm )
{
    ULONG        size = 0;
    PPROGDETAILS pd;
    if( !_wpQueryProgDetails( pgm, NULL, &size ) && !size ) return( NULL );
    if( !( pd = (PPROGDETAILS)SOMMalloc( size ) ) ) return( NULL );
    if( !_wpQueryProgDetails( pgm, pd, &size ) ) {
        SOMFree( pd );
        return( NULL );
    }
    return( pd );
}

/* One of the program's executable, parameters and directory changed. */
static void set_prog( WPProgram *pgm, ULONG id, PSZ text )
{
    PPROGDETAILS pd = prog_details( pgm );
    if( !pd ) return;
    if( id == ID_PGM_EXE ) pd->pszExecutable = text;
    else if( id == ID_PGM_PARAMS ) pd->pszParameters = text;
    else pd->pszStartupDir = text;
    _wpSetProgDetails( pgm, pd );
    SOMFree( pd );
}

/* The variable of the environment that has a program's languages, best
 * first with a ':' between two (ADR-0236). */
#define LANGUAGE_VAR "LANGUAGE="

/* The value of LANGUAGE in env (NAME=value\0 ... \0); "" without one. */
static const char *language_in( const char *env )
{
    for( ; env && *env; env += strlen( env ) + 1 )
        if( strnicmp( env, LANGUAGE_VAR, sizeof( LANGUAGE_VAR ) - 1 ) == 0 ) return( env + sizeof( LANGUAGE_VAR ) - 1 );
    return( "" );
}

/* The program's own languages become text; "" gives it its user's. The
 * other variables of its environment stay. */
static void set_language( WPProgram *pgm, const char *text )
{
    PPROGDETAILS pd = prog_details( pgm );
    const char  *old = pd ? (const char *)pd->pszEnvironment : NULL, *item;
    char        *env;
    size_t       n = 0;
    if( !pd ) return;
    for( item = old; item && *item; item += strlen( item ) + 1 ) n += strlen( item ) + 1;
    env = (char *)SOMMalloc( (ULONG)( n + sizeof( LANGUAGE_VAR ) + strlen( text ) + 2 ) );
    if( env ) {
        n = 0;
        for( item = old; item && *item; item += strlen( item ) + 1 ) {
            if( strnicmp( item, LANGUAGE_VAR, sizeof( LANGUAGE_VAR ) - 1 ) == 0 ) continue;
            strcpy( env + n, item );
            n += strlen( item ) + 1;
        }
        if( *text ) {
            strcpy( env + n, LANGUAGE_VAR );
            strcat( env + n, text );
            n += strlen( env + n ) + 1;
        }
        env[n] = '\0';
        pd->pszEnvironment = (PSZ)env;
        _wpSetProgDetails( pgm, pd );
        SOMFree( env );
    }
    SOMFree( pd );
}

/* ---- The Session page ---- */

/* The session type's and start state's buttons from the program. */
static void session_checks( HWND page, WPProgram *pgm )
{
    PPROGDETAILS pd = prog_details( pgm );
    ULONG        type = pd ? pd->progt.progc : PROG_DEFAULT, fl = pd ? pd->swpInitial.fl : 0;
    if( pd ) SOMFree( pd );
    check( page, ID_SES_PM, type == PROG_PM || type == PROG_DEFAULT );
    check( page, ID_SES_WINDOW, type == PROG_WINDOWABLEVIO );
    check( page, ID_SES_FULL, type == PROG_FULLSCREEN );
    check( page, ID_SES_MIN, ( fl & SWP_MINIMIZE ) != 0 );
    check( page, ID_SES_MAX, ( fl & SWP_MAXIMIZE ) != 0 );
    check( page, ID_SES_NORMAL, !( fl & ( SWP_MINIMIZE | SWP_MAXIMIZE ) ) );
}

/* The program's session type (`type`, a PROG_* value) or start state
 * (`fl`, SWP_MINIMIZE / SWP_MAXIMIZE / 0) changed; SESSION_KEEP keeps the
 * other. */
#define SESSION_KEEP ( (ULONG)~0U )
static void set_session( WPProgram *pgm, ULONG type, ULONG fl )
{
    PPROGDETAILS pd = prog_details( pgm );
    if( !pd ) return;
    if( type != SESSION_KEEP ) pd->progt.progc = type;
    if( fl != SESSION_KEEP ) pd->swpInitial.fl = fl;
    _wpSetProgDetails( pgm, pd );
    SOMFree( pd );
}

/* ---- The Association page ---- */

/* List `id`'s items from the comma-separated `items`. */
static void fill_list( HWND page, ULONG id, PSZ items )
{
    char        one[PAGE_TEXT_MAX];
    const char *at = items ? items : "";
    WinSendDlgItemMsg( page, id, LM_DELETEALL, 0, 0 );
    while( *at ) {
        const char *end = strchr( at, ',' );
        size_t      n = end ? (size_t)( end - at ) : strlen( at );
        if( n && n < sizeof( one ) ) {
            memcpy( one, at, n );
            one[n] = '\0';
            WinSendDlgItemMsg( page, id, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( one ) );
        }
        at = end ? end + 1 : at + n;
    }
}

/* Comma-separated `items` into `out` (`cap` bytes), whole items only: a
 * list too long ends at the last item that fits (code review 2026-12-14:
 * Undo's copy was cut inside an item). */
static void copy_items( char *out, size_t cap, PSZ items )
{
    size_t n = items ? strlen( items ) : 0;
    out[0] = '\0';
    if( !n ) return;
    if( n >= cap ) {
        n = cap - 1;
        while( n && items[n] != ',' ) n--;
    }
    memcpy( out, items, n );
    out[n] = '\0';
}

/* List `id`'s items joined with commas into `out` (`cap` bytes); FALSE
 * when they do not fit. */
static BOOL join_list( HWND page, ULONG id, char *out, size_t cap )
{
    LONG   i, n = LONGFROMMR( WinSendDlgItemMsg( page, id, LM_QUERYITEMCOUNT, 0, 0 ) );
    size_t len = 0;
    out[0] = '\0';
    for( i = 0; i < n; i++ ) {
        char   one[PAGE_TEXT_MAX];
        size_t k;
        one[0] = '\0';
        WinSendDlgItemMsg( page, id, LM_QUERYITEMTEXT, MPFROM2SHORT( (SHORT)i, sizeof( one ) ), MPFROMP( one ) );
        k = strlen( one );
        if( len + k + 2 > cap ) return( FALSE );
        if( len ) out[len++] = ',';
        memcpy( out + len, one, k + 1 );
        len += k;
    }
    return( TRUE );
}

/* `text` added at the end of list `id`, unless the list joined would no
 * longer fit what the program keeps: then refused with a beep (code
 * review 2026-12-14: the page showed it, the program never stored it). */
static BOOL add_item( HWND page, ULONG id, const char *text )
{
    char  v[PAGE_TEXT_MAX];
    SHORT at = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, id, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( text ) ) );
    if( at < 0 ) return( FALSE );
    if( join_list( page, id, v, sizeof( v ) ) ) return( TRUE );
    WinSendDlgItemMsg( page, id, LM_DELETEITEM, MPFROMSHORT( at ), 0 );
    WinAlarm( HWND_DESKTOP, WA_ERROR );
    return( FALSE );
}

/* Whether list `id` holds `text`. */
static BOOL list_has( HWND page, ULONG id, const char *text )
{
    SHORT at = (SHORT)SHORT1FROMMR(
        WinSendDlgItemMsg( page, id, LM_SEARCHSTRING, MPFROM2SHORT( LSS_CASESENSITIVE, LIT_FIRST ), MPFROMP( text ) ) );
    return( at != (SHORT)LIT_NONE );
}

/* The program's types and filters as the page's lists hold them. */
static void store_assoc( HWND page, WPProgram *pgm )
{
    char v[PAGE_TEXT_MAX];
    if( join_list( page, ID_ASC_TYPES, v, sizeof( v ) ) ) _wpSetAssociationType( pgm, v );
    if( join_list( page, ID_ASC_FILTERS, v, sizeof( v ) ) ) _wpSetAssociationFilter( pgm, v );
}

/* The View page's buttons from the folder's icon view format. */
static void view_checks( HWND page, WPFolder *folder )
{
    ULONG attr = wrp_wps_folder_icon_format( folder );
    BOOL  hidden = ( _wpQueryFldrAttr( folder, OPEN_CONTENTS ) & CV_TEXT ) != 0;
    check( page, ID_VIEW_ICON, ( attr & CV_ICON ) != 0 );
    check( page, ID_VIEW_FLOWED, ( attr & CV_NAME ) && ( attr & CV_FLOW ) );
    check( page, ID_VIEW_NAME, ( attr & CV_NAME ) && !( attr & CV_FLOW ) );
    check( page, ID_VIEW_NORMAL, !hidden && !( attr & CV_MINI ) );
    check( page, ID_VIEW_SMALL, !hidden && ( attr & CV_MINI ) != 0 );
    check( page, ID_VIEW_HIDDEN, hidden );
}

/* The tree and details pages' buttons from the folder's attributes. */
static void tree_checks( HWND page, WPFolder *folder )
{
    ULONG attr = _wpQueryFldrAttr( folder, OPEN_TREE );
    check( page, ID_TREE_LINES, ( attr & CA_TREELINE ) != 0 );
    check( page, ID_TREE_NOLINES, !( attr & CA_TREELINE ) );
    check( page, ID_TREE_NORMAL, ( attr & CV_ICON ) && !( attr & CV_MINI ) );
    check( page, ID_TREE_SMALL, ( attr & CV_ICON ) && ( attr & CV_MINI ) );
    check( page, ID_TREE_HIDDEN, ( attr & CV_TEXT ) != 0 );
}

static void details_checks( HWND page, WPFolder *folder )
{
    ULONG attr = _wpQueryFldrAttr( folder, OPEN_DETAILS );
    check( page, ID_DET_NORMAL, !( attr & CV_MINI ) );
    check( page, ID_DET_SMALL, ( attr & CV_MINI ) != 0 );
}

/* A View page's font entry: "points.face", empty for the system's. */
static void font_entry( HWND page, LONG *y, LONG cx, WPObject *obj, ULONG view, ULONG id, char *undo )
{
    entry( page, y, cx, "Font (e.g. 10.Helv; empty: the system's):", id, FONT_ENTRY_MAX );
    wrp_wps_folder_font( obj, view, undo, PAGE_TEXT_MAX );
    WinSetDlgItemText( page, id, undo );
}

/* The Background page's controls from the folder's background. */
static void background_controls( HWND page, WPFolder *folder )
{
    PSZ   image = NULL;
    ULONG mode = 0, scale = 1, type = 0, i;
    LONG  color = USE_GLOBAL_COLOR;
    SHORT sel = 0;
    _wpQueryFldrBackground( folder, &image, &mode, &scale, &type, &color );
    check( page, ID_BG_NONE, type != BACKGROUND_IMAGE );
    check( page, ID_BG_NORMAL, type == BACKGROUND_IMAGE && mode == BACKGROUND_NORMAL_IMAGE );
    check( page, ID_BG_TILED, type == BACKGROUND_IMAGE && mode == BACKGROUND_TILED_IMAGE );
    check( page, ID_BG_SCALED, type == BACKGROUND_IMAGE && mode == BACKGROUND_SCALED_IMAGE );
    check( page, ID_BG_FILLED, type == BACKGROUND_IMAGE && mode == WRP_BACKGROUND_FILLED_IMAGE );
    {
        /* Only when it differs: setting it may send EN_CHANGE, which
         * applies the page again. */
        char now[CCHMAXPATH];
        now[0] = '\0';
        WinQueryDlgItemText( page, ID_BG_FILE, sizeof( now ), now );
        if( strcmp( now, image ? image : "" ) != 0 ) WinSetDlgItemText( page, ID_BG_FILE, image ? image : (PSZ)"" );
    }
    for( i = 0; i < BG_COLORS; i++ ) if( bg_colors[i].rgb == color ) sel = (SHORT)( i + 1 );
    /* A colour not in the list (set by a program) selects none. */
    if( color != USE_GLOBAL_COLOR && sel == 0 ) sel = (SHORT)LIT_NONE;
    if( sel == (SHORT)LIT_NONE ) {
        SHORT at = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, ID_BG_COLORS, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        if( at != (SHORT)LIT_NONE ) WinSendDlgItemMsg( page, ID_BG_COLORS, LM_SELECTITEM, MPFROMSHORT( at ), MPFROMSHORT( FALSE ) );
    } else {
        WinSendDlgItemMsg( page, ID_BG_COLORS, LM_SELECTITEM, MPFROMSHORT( sel ), MPFROMSHORT( TRUE ) );
    }
}

/* The folder's background from the Background page's controls: the image
 * mode button `button` (0: the checked one), the file, the colour. */
static void background_apply( HWND page, WPFolder *folder, ULONG button )
{
    char  file[CCHMAXPATH];
    PSZ   image = NULL;
    ULONG mode = 0, scale = 1, type = 0;
    LONG  color = USE_GLOBAL_COLOR;
    SHORT sel;
    _wpQueryFldrBackground( folder, &image, &mode, &scale, &type, &color );
    if( !button ) {
        for( button = ID_BG_NONE; button < ID_BG_SCALED && !LONGFROMMR( WinSendDlgItemMsg( page, button, BM_QUERYCHECK, 0, 0 ) ); button++ ) {}
        if( LONGFROMMR( WinSendDlgItemMsg( page, ID_BG_FILLED, BM_QUERYCHECK, 0, 0 ) ) ) button = ID_BG_FILLED;
    }
    type = button == ID_BG_NONE ? BACKGROUND_COLOR_ONLY : BACKGROUND_IMAGE;
    if( button == ID_BG_NORMAL ) mode = BACKGROUND_NORMAL_IMAGE;
    if( button == ID_BG_TILED ) mode = BACKGROUND_TILED_IMAGE;
    if( button == ID_BG_SCALED ) mode = BACKGROUND_SCALED_IMAGE;
    if( button == ID_BG_FILLED ) mode = WRP_BACKGROUND_FILLED_IMAGE;
    WinQueryDlgItemText( page, ID_BG_FILE, sizeof( file ), file );
    sel = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, ID_BG_COLORS, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    if( sel == 0 ) color = USE_GLOBAL_COLOR;
    else if( sel > 0 && (ULONG)sel <= BG_COLORS ) color = bg_colors[sel - 1].rgb;
    _wpSetFldrBackground( folder, file, mode, scale, type, color );
    background_controls( page, folder );
}

/* The Menu page's Open as list: the data file's own associations by
 * title, each item's handle its program's (one gone left out). */
static void fill_menu( HWND page, WPObject *file )
{
    HOBJECT h[WPMENUID_OPENAS_MAX];
    ULONG   n = wrp_wps_menu_programs( file, h ), i;
    WinSendDlgItemMsg( page, ID_MENU_OWN, LM_DELETEALL, 0, 0 );
    for( i = 0; i < n; i++ ) {
        WPObject *prog = _wpclsQueryObject( _WPObject, h[i] );
        char      title[WRP_WPS_TITLE_SHOWN];
        SHORT     at;
        PSZ       t;
        if( !prog ) continue;
        t = wrp_wps_shown_title( prog );
        snprintf( title, sizeof( title ), "%s", t ? t : "" );
        _wpUnlockObject( prog );
        at = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, ID_MENU_OWN, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( title ) ) );
        if( at >= 0 ) WinSendDlgItemMsg( page, ID_MENU_OWN, LM_SETITEMHANDLE, MPFROMSHORT( at ), MPFROMLONG( h[i] ) );
    }
}

/* Add program `add` to the file's own associations (once, at most
 * WPMENUID_OPENAS_MAX), or take program `del` out of them. */
static void change_menu( HWND page, WPObject *file, HOBJECT add, HOBJECT del )
{
    HOBJECT h[WPMENUID_OPENAS_MAX];
    ULONG   n = wrp_wps_menu_programs( file, h ), i, k = 0;
    for( i = 0; i < n; i++ ) {
        if( h[i] == add ) add = 0;
        if( h[i] != del ) h[k++] = h[i];
    }
    if( add ) {
        if( k >= WPMENUID_OPENAS_MAX ) { WinAlarm( HWND_DESKTOP, WA_ERROR ); return; }
        h[k++] = add;
    }
    wrp_wps_set_menu_programs( file, h, k );
    fill_menu( page, file );
}

/* A list ASSOC_LIST_ROWS rows high at `x`, `cx` wide, its label above. */
static void list_box( HWND page, LONG *y, LONG x, LONG cx, PSZ label, ULONG id )
{
    *y -= LABEL_CY;
    control( page, WC_STATIC, TR( label ), SS_TEXT | DT_LEFT | DT_VCENTER, x, *y, cx, LABEL_CY, 0 );
    *y -= ASSOC_LIST_ROWS * ROW_CY;
    control( page, WC_LISTBOX, "", 0, x, *y, cx, ASSOC_LIST_ROWS * ROW_CY, id );
}

/* The views the Sort page's choice sorts: OPEN_CONTENTS, OPEN_DETAILS or
 * 0 (both). */
static ULONG sort_view( HWND page )
{
    if( WinSendDlgItemMsg( page, ID_SORT_VIEW_ICON, BM_QUERYCHECK, 0, 0 ) ) return( OPEN_CONTENTS );
    if( WinSendDlgItemMsg( page, ID_SORT_VIEW_DETAILS, BM_QUERYCHECK, 0, 0 ) ) return( OPEN_DETAILS );
    return( 0 );
}

/* The Sort page being filled: its lists' LN_SELECT then is its own
 * choice, not the user's (the page's thread only). */
static int filling_sort;

/* The Sort page from the folder: its classes (the sort class chosen), the
 * sort class's fields (the chosen view's field chosen), "always". */
static void fill_sort( HWND page, WPFolder *folder )
{
    SOMClass *classes[WRP_WPS_SORT_CLASSES_MAX];
    PSZ       titles[WRP_WPS_SORT_FIELDS_MAX];
    SOMClass *now = (SOMClass *)_wpQueryFldrSortClass( folder );
    ULONG     n = wrp_wps_sort_classes( folder, classes, WRP_WPS_SORT_CLASSES_MAX ), i, index;
    BOOL      always;
    filling_sort++;
    WinSendDlgItemMsg( page, ID_SORT_CLASS, LM_DELETEALL, 0, 0 );
    for( i = 0; i < n; i++ )
        WinSendDlgItemMsg( page, ID_SORT_CLASS, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( _somGetName( classes[i] ) ) );
    for( i = 0; i < n; i++ )
        if( classes[i] == now ) WinSendDlgItemMsg( page, ID_SORT_CLASS, LM_SELECTITEM, MPFROMSHORT( i ), MPFROMSHORT( TRUE ) );
    n = wrp_wps_sort_fields( folder, titles, NULL, WRP_WPS_SORT_FIELDS_MAX );
    WinSendDlgItemMsg( page, ID_SORT_LIST, LM_DELETEALL, 0, 0 );
    for( i = 0; i < n; i++ )
        WinSendDlgItemMsg( page, ID_SORT_LIST, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( TR( titles[i] ) ) );
    wrp_wps_folder_view_sort( folder, sort_view( page ), &index, &always );
    WinSendDlgItemMsg( page, ID_SORT_LIST, LM_SELECTITEM, MPFROMSHORT( index ), MPFROMSHORT( TRUE ) );
    check( page, ID_SORT_ALWAYS, always );
    filling_sort--;
}

/* The sort class named `name` among the page's classes; WPFileSystem
 * without it. */
static SOMClass *sort_class_named( WPFolder *folder, const char *name )
{
    SOMClass *classes[WRP_WPS_SORT_CLASSES_MAX];
    ULONG     n = wrp_wps_sort_classes( folder, classes, WRP_WPS_SORT_CLASSES_MAX ), i;
    for( i = 0; i < n; i++ )
        if( strcmp( _somGetName( classes[i] ), name ) == 0 ) return( classes[i] );
    return( _WPFileSystem );
}

/* ---- File pages: the .SUBJECT and .COMMENTS EAs ---- */

/* The object's file name, fully qualified, into `path` (CCHMAXPATH). */
static BOOL file_path( WPObject *obj, char *path )
{
    ULONG cb = CCHMAXPATH;
    return( _wpQueryRealName( (WPFileSystem *)obj, path, &cb, TRUE ) );
}

/* The text of an EAT_ASCII value, or of an EAT_MVMT's first EAT_ASCII
 * entry, into `out` (cap bytes); "" when there is none. */
static void ea_text( WPObject *obj, const char *name, char *out, ULONG cap )
{
    char           path[CCHMAXPATH];
    ULONG          len = 0, at = 0, n;
    USHORT         type;
    unsigned char *v;
    out[0] = '\0';
    if( !file_path( obj, path ) || !( v = wrp_wps_read_ea( path, name, &len ) ) ) return;
    if( len >= 2 ) {
        memcpy( &type, v, 2 );
        /* The first entry's type is 2 bytes at 6 (code review 2026-12-16:
         * a value of 6 or 7 bytes read past it). */
        if( type == EAT_MVMT && len >= 8 ) at = 6, memcpy( &type, v + 6, 2 );
        if( type == EAT_ASCII && at + 4 <= len ) {
            USHORT l;
            memcpy( &l, v + at + 2, 2 );
            n = l < len - at - 4 ? l : len - at - 4;
            if( n >= cap ) n = cap - 1;
            memcpy( out, v + at + 4, n );
            out[n] = '\0';
        }
    }
    SOMFree( v );
}

/* `text` as the EA `name`: an EAT_ASCII value, or with `multi` an EAT_MVMT
 * of one EAT_ASCII entry (as .COMMENTS is kept); "" removes it. */
static BOOL set_ea_text( WPObject *obj, const char *name, const char *text, BOOL multi )
{
    char          path[CCHMAXPATH];
    unsigned char v[6 + 4 + PAGE_TEXT_MAX];
    USHORT        n = (USHORT)strlen( text ), at = 0, w;
    if( !file_path( obj, path ) || n >= PAGE_TEXT_MAX ) return( FALSE );
    if( !n ) return( wrp_wps_write_ea( path, name, NULL, 0 ) );
    if( multi ) {
        w = EAT_MVMT; memcpy( v, &w, 2 );
        w = 0;        memcpy( v + 2, &w, 2 );   /* the codepage: the default */
        w = 1;        memcpy( v + 4, &w, 2 );   /* one entry */
        at = 6;
    }
    w = EAT_ASCII; memcpy( v + at, &w, 2 );
    memcpy( v + at + 2, &n, 2 );
    memcpy( v + at + 4, text, n );
    return( wrp_wps_write_ea( path, name, v, at + 4u + n ) );
}

/* The ASCII entries of EA `name` (an EAT_MVMT, an EAT_MVST, or a single
 * EAT_ASCII), each given to `fn` with its length; FALSE when there is no
 * such EA. Entries of other types are passed over; a short value ends the
 * walk. */
static BOOL ea_entries( WPObject *obj, const char *name, void ( *fn )( void *, const char *, USHORT ), void *arg, BOOL *all )
{
    char           path[CCHMAXPATH];
    ULONG          len = 0, at, k;
    USHORT         type, count = 1, etype, l;
    unsigned char *v;
    if( all ) *all = TRUE;
    if( !file_path( obj, path ) || !( v = wrp_wps_read_ea( path, name, &len ) ) ) return( FALSE );
    if( all ) *all = FALSE;
    if( len < 2 ) { SOMFree( v ); return( TRUE ); }
    memcpy( &type, v, 2 );
    at = 0;
    if( type == EAT_MVMT || type == EAT_MVST ) {
        if( len < 6 ) { SOMFree( v ); return( TRUE ); }
        memcpy( &count, v + 4, 2 );
        at = 6;
        /* A single-typed field names its type once (Control Program
         * Guide, "Multi-Valued, Single-Typed"). */
        if( type == EAT_MVST ) {
            if( at + 2 > len ) { SOMFree( v ); return( TRUE ); }
            memcpy( &etype, v + at, 2 );
            at += 2;
        }
    }
    if( all ) *all = count <= EA_ENTRIES_MAX;
    for( k = 0; k < count && k < EA_ENTRIES_MAX; k++ ) {
        if( type != EAT_MVST ) {
            if( at + 2 > len ) break;
            memcpy( &etype, v + at, 2 );
            at += 2;
        }
        if( at + 2 > len ) break;
        memcpy( &l, v + at, 2 );
        at += 2;
        if( l > len - at ) break;
        if( etype == EAT_ASCII ) fn( arg, (const char *)v + at, l );
        else if( all ) *all = FALSE;
        at += l;
    }
    if( all && k < count ) *all = FALSE;
    SOMFree( v );
    return( TRUE );
}

/* Joining entries into one text with separators, at most `cap` bytes. */
typedef struct { char *out; ULONG cap, n; char sep; BOOL whole; } Joined;

static void join_entry( void *arg, const char *text, USHORT l )
{
    Joined *j = (Joined *)arg;
    ULONG   room;
    if( memchr( text, j->sep, l ) || memchr( text, '\0', l ) ) j->whole = FALSE;
    if( j->n && j->n + 2 < j->cap ) { j->out[j->n++] = j->sep; j->out[j->n++] = ' '; }
    else if( j->n ) j->whole = FALSE;
    room = j->cap - 1 - j->n;
    if( l > room ) { l = (USHORT)room; j->whole = FALSE; }
    memcpy( j->out + j->n, text, l );
    j->n += l;
    j->out[j->n] = '\0';
}

/* The key phrases, "a; b; c": whether that is all the EA holds. One with
 * more (too long, entries other than text, a phrase with the separator in
 * it) is shown but not changed, as writing the text back would lose the
 * rest (code review 2026-12-17). */
static BOOL key_phrases( WPObject *obj, char *out, ULONG cap )
{
    Joined j;
    BOOL   all = TRUE;
    j.out = out; j.cap = cap; j.n = 0; j.sep = KEY_SEPARATOR; j.whole = TRUE;
    out[0] = '\0';
    ea_entries( obj, ".KEYPHRASES", join_entry, &j, &all );
    return( all && j.whole );
}

/* `text`'s phrases, separated by KEY_SEPARATOR and trimmed, as the
 * .KEYPHRASES EA: an EAT_MVST of EAT_ASCII entries (the Guide's example);
 * none removes it. */
static BOOL set_key_phrases( WPObject *obj, const char *text )
{
    char          path[CCHMAXPATH];
    unsigned char v[8 + 2 * EA_ENTRIES_MAX + PAGE_TEXT_MAX];
    USHORT        w, count = 0, l;
    ULONG         at = 8;
    const char   *p = text, *end, *a, *b;
    if( !file_path( obj, path ) || strlen( text ) >= PAGE_TEXT_MAX ) return( FALSE );
    while( *p && count < EA_ENTRIES_MAX ) {
        end = strchr( p, KEY_SEPARATOR );
        if( !end ) end = p + strlen( p );
        for( a = p; a < end && *a == ' '; a++ );
        for( b = end; b > a && b[-1] == ' '; b-- );
        if( b > a ) {
            l = (USHORT)( b - a );
            memcpy( v + at, &l, 2 );
            memcpy( v + at + 2, a, l );
            at += 2u + l;
            count++;
        }
        p = *end ? end + 1 : end;
    }
    if( !count ) return( wrp_wps_write_ea( path, ".KEYPHRASES", NULL, 0 ) );
    w = EAT_MVST;  memcpy( v, &w, 2 );
    w = 0;         memcpy( v + 2, &w, 2 );   /* the codepage: the default */
    memcpy( v + 4, &count, 2 );
    w = EAT_ASCII; memcpy( v + 6, &w, 2 );
    return( wrp_wps_write_ea( path, ".KEYPHRASES", v, at ) );
}

/* The largest .HISTORY value written (an EA value holds at most 64 KB). */
#define HISTORY_EA_MAX 65000

/* `text` and today's date ("YYYY-MM-DD") added as the last entry of the
 * file's .HISTORY (the Control Program Guide's "PERSON ACTION DATE"
 * entries, the person and the action as typed): an EAT_MVMT of EAT_ASCII
 * entries, one already there kept as it is (a single EAT_ASCII value
 * becomes the first of the list). FALSE without text, or past
 * HISTORY_EA_MAX or EA_ENTRIES_MAX entries. */
static BOOL add_history( WPObject *obj, const char *text )
{
    char           path[CCHMAXPATH], entry_text[PAGE_TEXT_MAX + 16];
    DATETIME       now;
    ULONG          len = 0, at;
    USHORT         type = 0, count = 0, w, l;
    unsigned char *old, *v;
    BOOL           ok;
    while( *text == ' ' ) text++;
    if( !*text || strlen( text ) >= PAGE_TEXT_MAX || !file_path( obj, path ) ) return( FALSE );
    DosGetDateTime( &now );
    snprintf( entry_text, sizeof( entry_text ), "%s %04u-%02u-%02u", text, (unsigned)now.year, (unsigned)now.month,
              (unsigned)now.day );
    l = (USHORT)strlen( entry_text );
    old = wrp_wps_read_ea( path, ".HISTORY", &len );
    if( old && len >= 2 ) memcpy( &type, old, 2 );
    if( !old || len < 2 ) len = 0;
    if( len && type != EAT_MVMT && type != EAT_MVST && type != EAT_ASCII ) { SOMFree( old ); return( FALSE ); }
    if( len && type != EAT_ASCII ) {
        if( len < 6 ) { SOMFree( old ); return( FALSE ); }
        memcpy( &count, old + 4, 2 );
    }
    if( count >= EA_ENTRIES_MAX || len + 10u + l > HISTORY_EA_MAX || !( v = (unsigned char *)SOMMalloc( len + 16u + l ) ) ) {
        if( old ) SOMFree( old );
        return( FALSE );
    }
    if( !len || type == EAT_ASCII ) {
        /* A list made: its header, then the old single value whole. */
        w = EAT_MVMT; memcpy( v, &w, 2 );
        w = 0;        memcpy( v + 2, &w, 2 );
        count = len ? 1 : 0;
        at = 6;
        if( len ) { memcpy( v + at, old, len ); at += len; }
    } else {
        memcpy( v, old, len );
        at = len;
    }
    /* An entry of a multi-typed list names its type; a single-typed one's
     * does not. */
    if( !len || type != EAT_MVST ) { w = EAT_ASCII; memcpy( v + at, &w, 2 ); at += 2; }
    memcpy( v + at, &l, 2 );
    memcpy( v + at + 2, entry_text, l );
    at += 2u + l;
    count++;
    memcpy( v + 4, &count, 2 );
    ok = wrp_wps_write_ea( path, ".HISTORY", v, at );
    SOMFree( v );
    if( old ) SOMFree( old );
    return( ok );
}

/* One .HISTORY entry into the list box. */
static void history_item( void *arg, const char *text, USHORT l )
{
    char line[PAGE_TEXT_MAX];
    if( l >= sizeof( line ) ) l = sizeof( line ) - 1;
    memcpy( line, text, l );
    line[l] = '\0';
    WinSendMsg( *(HWND *)arg, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
}

/* A file date and time as "YYYY-MM-DD HH:MM:SS" (TODO(unverified): the
 * country's format is not followed). */
static void date_text( char *out, size_t cap, PSZ label, FDATE d, FTIME t )
{
    snprintf( out, cap, "%s %04u-%02u-%02u %02u:%02u:%02u", TR( label ), 1980u + d.year, (unsigned)d.month, (unsigned)d.day,
              (unsigned)t.hours, (unsigned)t.minutes, 2u * t.twosecs );
}

/* File 3's check boxes from the file's attributes. */
static void attr_checks( HWND page, WPObject *obj )
{
    ULONG a = _wpQueryAttr( (WPFileSystem *)obj );
    check( page, ID_FILE_ARCHIVED, ( a & FILE_ARCHIVED ) != 0 );
    check( page, ID_FILE_READONLY, ( a & FILE_READONLY ) != 0 );
    check( page, ID_FILE_HIDDEN, ( a & FILE_HIDDEN ) != 0 );
    check( page, ID_FILE_SYSTEM, ( a & FILE_SYSTEM ) != 0 );
}

/* A read-only line of text. */
static void text_line( HWND page, LONG *y, LONG cx, PSZ text, ULONG id )
{
    *y -= LABEL_CY;
    control( page, WC_STATIC, text, SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, *y, cx - 2 * MARGIN, LABEL_CY, id );
}

/* `units` allocation units of `sectors` sectors of `bytes` bytes, in
 * kilobytes: 64-bit, so a disk of more than 4 TB is not cut short (code
 * review 2026-12-05: the 32-bit sum wrapped). */
static unsigned long long kilobytes( ULONG units, ULONG sectors, USHORT bytes )
{
    return( (unsigned long long)units * sectors * bytes / 1024 );
}

/* The folder Menu page's controls from the folder's and the system's
 * settings. */
static void folder_menu_controls( HWND page, WPFolder *folder )
{
    ULONG v = wrp_wps_folder_menu_bar_setting( folder );
    check( page, ID_FMENU_SYSTEM, v == MENUBAR_DEFAULT );
    check( page, ID_FMENU_ON, v == MENUBAR_ON );
    check( page, ID_FMENU_OFF, v == MENUBAR_OFF );
    check( page, ID_FMENU_ALL, wrp_wps_folder_menu_bars() );
}

/* The Archive page's controls from the settings. */
static void archive_controls( HWND page )
{
    BOOL  create, recovery;
    ULONG timeout;
    char  t[16], shown[16];
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    check( page, ID_ARC_CREATE, create );
    check( page, ID_ARC_RECOVERY, recovery );
    /* Set only when it differs, so the entry's own typing is left. */
    snprintf( t, sizeof( t ), "%lu", (unsigned long)timeout );
    WinQueryDlgItemText( page, ID_ARC_TIMEOUT, sizeof( shown ), shown );
    if( strcmp( t, shown ) ) WinSetDlgItemText( page, ID_ARC_TIMEOUT, t );
}

/* The recovery choices' wait as typed, in seconds: taken when it is a
 * number up to the bound. */
static void archive_timeout_typed( HWND page )
{
    char  t[16], *end;
    BOOL  create, recovery;
    ULONG was, v;
    WinQueryDlgItemText( page, ID_ARC_TIMEOUT, sizeof( t ), t );
    v = strtoul( t, &end, 10 );
    if( !t[0] || *end || v > WRP_WPS_ARCHIVE_TIMEOUT_MAX ) return;
    wrp_wps_archive_settings( &create, &recovery, &was );
    if( v != was ) wrp_wps_set_archive_settings( create, recovery, v );
}

/* The page's controls, and the values Undo puts back. */
static void build_page( HWND page, WrpPage *p, LONG cx, LONG cy )
{
    WPObject *obj = p->obj;
    LONG      y = cy - MARGIN, top;
    PSZ       s;
    switch( p->kind ) {
    case WRP_PAGE_GENERAL:
        entry( page, &y, cx, "Title:", ID_GEN_TITLE, WP_MAX_TITLE - 1 );
        s = _wpQueryTitle( obj );
        strncpy( p->text[0], s ? s : "", PAGE_TEXT_MAX - 1 );
        strncpy( p->text[2], s ? wrp_wps_shown_title( obj ) : (PSZ)"", PAGE_TEXT_MAX - 1 );
        WinSetDlgItemText( page, ID_GEN_TITLE, p->text[2] );
        y -= LABEL_CY;
        control( page, WC_STATIC, TR( "Icon:" ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        /* The icon (drawn in WM_PAINT), Find... beside it to pick an icon
         * file, and the file's name below it (empty: the class's icon). */
        y -= GROUP_GAP + ICON_CX;
        control( page, WC_BUTTON, TR( "Find..." ), BS_PUSHBUTTON, MARGIN + 2 * ICON_CX + MARGIN, y + ( ICON_CX - ROW_CY ) / 2,
                 FIND_CX, ROW_CY, ID_GEN_FIND );
        y -= GROUP_GAP;
        entry( page, &y, cx, "Icon file:", ID_GEN_ICONFILE, CCHMAXPATH - 1 );
        strncpy( p->text[1], wrp_wps_icon_file( obj ), PAGE_TEXT_MAX - 1 );
        WinSetDlgItemText( page, ID_GEN_ICONFILE, p->text[1] );
        y -= GROUP_GAP + ROW_CY;
        control( page, WC_BUTTON, TR( "Template" ), BS_CHECKBOX, MARGIN, y, cx - 2 * MARGIN, ROW_CY, ID_GEN_TEMPLATE );
        p->value[0] = ( _wpQueryStyle( obj ) & OBJSTYLE_TEMPLATE ) != 0;
        check( page, ID_GEN_TEMPLATE, p->value[0] );
        /* An object a package made through the Workplace Shell names it
         * (ADR-0170 decision 6), so the user knows whose it is. */
        if( ( s = _wpQueryObjectID( obj ) ) != NULL && *s ) {
            char owner[128], line[256];
            if( PrfQueryProfileString( HINI_USERPROFILE, OWNERS_APP, s, "", owner, sizeof( owner ) ) && owner[0] ) {
                snprintf( line, sizeof( line ), TR( "Made by package %s" ), owner );
                y -= GROUP_GAP;
                text_line( page, &y, cx, line, ID_GEN_PACKAGE );
            }
        }
        break;
    case WRP_PAGE_FILE1: {
        char path[CCHMAXPATH];
        y -= LABEL_CY;
        control( page, WC_STATIC, TR( "Physical name:" ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        text_line( page, &y, cx, file_path( obj, path ) ? path : "", ID_FILE_NAME );
        y -= GROUP_GAP;
        entry( page, &y, cx, "Subject:", ID_FILE_SUBJECT, SUBJECT_MAX );
        ea_text( obj, ".SUBJECT", p->text[0], SUBJECT_MAX + 1 );
        WinSetDlgItemText( page, ID_FILE_SUBJECT, p->text[0] );
        break;
    }
    case WRP_PAGE_FILE2: {
        WPFileSystem *f = (WPFileSystem *)obj;
        FDATE d;
        FTIME t;
        char  line[128];
        _wpQueryLastWrite( f, &d, &t );
        date_text( line, sizeof( line ), "Last write:", d, t );
        text_line( page, &y, cx, line, ID_FILE_WRITTEN );
        _wpQueryLastAccess( f, &d, &t );
        date_text( line, sizeof( line ), "Last access:", d, t );
        text_line( page, &y, cx, line, ID_FILE_ACCESSED );
        _wpQueryCreation( f, &d, &t );
        date_text( line, sizeof( line ), "Creation:", d, t );
        text_line( page, &y, cx, line, ID_FILE_CREATED );
        y -= GROUP_GAP;
        snprintf( line, sizeof( line ), TR( "File size: %lu bytes" ), (unsigned long)_wpQueryFileSize( f ) );
        text_line( page, &y, cx, line, ID_FILE_SIZE );
        snprintf( line, sizeof( line ), TR( "Extended attributes: %lu bytes" ), (unsigned long)_wpQueryEASize( f ) );
        text_line( page, &y, cx, line, ID_FILE_EASIZE );
        break;
    }
    case WRP_PAGE_DISK: {
        ULONG      drive = _wpQueryLogicalDrive( (WPDisk *)obj );
        char       line[256], fs[64] = "", label[12] = "", device[3] = { (char)( 'A' + drive - 1 ), ':', '\0' };
        ULONG      buf[75];
        ULONG      cb = sizeof( buf );
        FSALLOCATE a;
        PFSQBUFFER2 q = (PFSQBUFFER2)buf;
        snprintf( line, sizeof( line ), TR( "Drive: %s" ), device );
        text_line( page, &y, cx, line, ID_DISK_DRIVE );
        /* The file system driver's name follows the device's and its NUL. */
        if( DosQueryFSAttach( device, 0, FSAIL_QUERYNAME, q, &cb ) == NO_ERROR
            && offsetof( FSQBUFFER2, szName ) + q->cbName + 1UL + q->cbFSDName < cb )
            snprintf( fs, sizeof( fs ), "%s", (char *)q->szName + q->cbName + 1 );
        snprintf( line, sizeof( line ), TR( "File system: %s" ), fs );
        text_line( page, &y, cx, line, ID_DISK_FS );
        /* FSIL_VOLSER: the serial number (ULONG), then the label's length
         * (BYTE) and the label. */
        memset( buf, 0, sizeof( buf ) );
        if( DosQueryFSInfo( drive, FSIL_VOLSER, buf, 64 ) == NO_ERROR && buf[4] <= 11 )
            strncat( label, (char *)buf + 5, buf[4] );
        snprintf( line, sizeof( line ), TR( "Label: %s" ), label );
        text_line( page, &y, cx, line, ID_DISK_LABEL );
        y -= GROUP_GAP;
        if( DosQueryFSInfo( drive, FSIL_ALLOC, &a, sizeof( a ) ) == NO_ERROR ) {
            snprintf( line, sizeof( line ), TR( "Total size: %llu KB" ), kilobytes( a.cUnit, a.cSectorUnit, a.cbSector ) );
            text_line( page, &y, cx, line, ID_DISK_TOTAL );
            snprintf( line, sizeof( line ), TR( "Free space: %llu KB" ), kilobytes( a.cUnitAvail, a.cSectorUnit, a.cbSector ) );
            text_line( page, &y, cx, line, ID_DISK_FREE );
        }
        break;
    }
    case WRP_PAGE_PACKAGE: {
        /* A package's identity and its signer (ADR-0165): read only. */
        WRPPACKAGE info = { .cb = sizeof( info ) };
        char line[320], signer[WRP_FINGERPRINT_SIZE];
        BOOL known = file_path( obj, line ) && WrpQueryPackage( (PCSZ)line, &info ) == NO_ERROR;
        APIRET rc = known ? WrpQueryPackageSigner( (PCSZ)line, signer, sizeof( signer ) ) : ERROR_BAD_FORMAT;
        snprintf( line, sizeof( line ), TR( "ID: %s" ), known ? info.szId : "" );
        text_line( page, &y, cx, line, ID_PKG_ID );
        snprintf( line, sizeof( line ), TR( "Version: %s" ), known ? info.szVersion : "" );
        text_line( page, &y, cx, line, ID_PKG_VERSION );
        snprintf( line, sizeof( line ), TR( "Program: %s" ), known ? info.szProgram : "" );
        text_line( page, &y, cx, line, ID_PKG_PROGRAM );
        y -= GROUP_GAP;
        if( rc != NO_ERROR ) snprintf( line, sizeof( line ), "%s", TR( "Signed by: the signature does not hold" ) );
        else if( !signer[0] ) snprintf( line, sizeof( line ), "%s", TR( "Signed by: nobody (not signed)" ) );
        else snprintf( line, sizeof( line ), TR( "Signed by: %s" ), signer );
        /* An OpenPGP fingerprint takes two lines: one cut off could not be
         * compared with the publisher's. */
        if( rc == NO_ERROR && strlen( signer ) > PKG_SIGNER_LINE ) {
            char first[PKG_SIGNER_LINE + 1];
            snprintf( first, sizeof( first ), "%s", signer );
            snprintf( line, sizeof( line ), TR( "Signed by: %s" ), first );
            text_line( page, &y, cx, line, ID_PKG_SIGNER );
            strcpy( line, signer + PKG_SIGNER_LINE + 1 );
            text_line( page, &y, cx, line, ID_PKG_SIGNER2 );
        } else text_line( page, &y, cx, line, ID_PKG_SIGNER );
        break;
    }
    case WRP_PAGE_FILE3:
        entry( page, &y, cx, "Comments:", ID_FILE_COMMENTS, PAGE_TEXT_MAX - 1 );
        ea_text( obj, ".COMMENTS", p->text[0], PAGE_TEXT_MAX );
        WinSetDlgItemText( page, ID_FILE_COMMENTS, p->text[0] );
        entry( page, &y, cx, "Key phrases (separated by ;):", ID_FILE_KEYS, PAGE_TEXT_MAX - 1 );
        p->value[KEYS_KEPT] = !key_phrases( obj, p->text[1], PAGE_TEXT_MAX );
        WinSetDlgItemText( page, ID_FILE_KEYS, p->text[1] );
        WinSendDlgItemMsg( page, ID_FILE_KEYS, EM_SETREADONLY, MPFROMSHORT( (SHORT)p->value[KEYS_KEPT] ), 0 );
        /* The history, as the file's programs wrote it (.HISTORY: "PERSON
         * ACTION DATE" entries), and a new entry's person and action with
         * Add, which dates it (round nine S5). */
        y -= LABEL_CY;
        control( page, WC_STATIC, TR( "History:" ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        y -= HISTORY_ROWS * LABEL_CY + 4;
        {
            HWND list = control( page, WC_LISTBOX, "", 0, MARGIN, y, cx - 2 * MARGIN, HISTORY_ROWS * LABEL_CY + 4, ID_FILE_HISTORY );
            if( list ) ea_entries( obj, ".HISTORY", history_item, &list, NULL );
        }
        y -= ROW_CY + 2;
        {
            HWND e = control( page, WC_ENTRYFIELD, "", ES_MARGIN | ES_AUTOSCROLL, MARGIN, y,
                              cx - 3 * MARGIN - HISTORY_ADD_CX, ROW_CY, ID_FILE_HISTORY_NEW );
            WinSendMsg( e, EM_SETTEXTLIMIT, MPFROMSHORT( PAGE_TEXT_MAX - 1 ), 0 );
            control( page, WC_BUTTON, TR( "~Add" ), BS_PUSHBUTTON, cx - MARGIN - HISTORY_ADD_CX, y, HISTORY_ADD_CX, ROW_CY,
                     ID_FILE_HISTORY_ADD );
        }
        y -= GROUP_GAP;
        top = group_start( &y );
        {
            /* Two columns: four rows would reach over the notebook's status
             * line. */
            LONG half = ( cx - 4 * MARGIN ) / 2;
            y -= ROW_CY;
            control( page, WC_BUTTON, TR( "Archived" ), BS_CHECKBOX, 2 * MARGIN, y, half, ROW_CY, ID_FILE_ARCHIVED );
            control( page, WC_BUTTON, TR( "Read only" ), BS_CHECKBOX, 2 * MARGIN + half, y, half, ROW_CY, ID_FILE_READONLY );
            y -= ROW_CY;
            control( page, WC_BUTTON, TR( "Hidden" ), BS_CHECKBOX, 2 * MARGIN, y, half, ROW_CY, ID_FILE_HIDDEN );
            control( page, WC_BUTTON, TR( "System" ), BS_CHECKBOX, 2 * MARGIN + half, y, half, ROW_CY, ID_FILE_SYSTEM );
        }
        group( page, top, &y, cx, "Flags" );
        p->value[0] = _wpQueryAttr( (WPFileSystem *)obj );
        attr_checks( page, obj );
        break;
    case WRP_PAGE_WINDOW:
        top = group_start( &y );
        radio( page, &y, cx, "Hide button", ID_WIN_HIDEBTN );
        radio( page, &y, cx, "Minimize button", ID_WIN_MINBTN );
        group( page, top, &y, cx, "Button appearance" );
        top = group_start( &y );
        radio( page, &y, cx, "Hide window", ID_WIN_MINHIDE );
        radio( page, &y, cx, "Minimize window to viewer", ID_WIN_MINVIEWER );
        radio( page, &y, cx, "Minimize window to desktop", ID_WIN_MINDESKTOP );
        group( page, top, &y, cx, "Minimize button behavior" );
        top = group_start( &y );
        radio( page, &y, cx, "Display existing window", ID_WIN_EXISTING );
        radio( page, &y, cx, "Create new window", ID_WIN_NEW );
        group( page, top, &y, cx, "Object open behavior" );
        p->value[0] = _wpQueryButtonAppearance( obj );
        p->value[1] = _wpQueryMinWindow( obj );
        p->value[2] = _wpQueryConcurrentView( obj );
        window_checks( page, obj );
        break;
    case WRP_PAGE_PROGRAM: {
        PPROGDETAILS pd = prog_details( (WPProgram *)obj );
        entry( page, &y, cx, "Path and file name:", ID_PGM_EXE, CCHMAXPATH - 1 );
        entry( page, &y, cx, "Parameters:", ID_PGM_PARAMS, PAGE_TEXT_MAX - 1 );
        entry( page, &y, cx, "Working directory:", ID_PGM_DIR, CCHMAXPATH - 1 );
        entry( page, &y, cx, "Language, such as ja_JP (empty: yours):", ID_PGM_LANGUAGE, PAGE_TEXT_MAX - 1 );
        if( pd ) {
            strncpy( p->text[0], pd->pszExecutable ? pd->pszExecutable : "", PAGE_TEXT_MAX - 1 );
            strncpy( p->text[1], pd->pszParameters ? pd->pszParameters : "", PAGE_TEXT_MAX - 1 );
            strncpy( p->text[2], pd->pszStartupDir ? pd->pszStartupDir : "", PAGE_TEXT_MAX - 1 );
            strncpy( p->text[3], language_in( (const char *)pd->pszEnvironment ), PAGE_TEXT_MAX - 1 );
            SOMFree( pd );
        }
        WinSetDlgItemText( page, ID_PGM_EXE, p->text[0] );
        WinSetDlgItemText( page, ID_PGM_PARAMS, p->text[1] );
        WinSetDlgItemText( page, ID_PGM_DIR, p->text[2] );
        WinSetDlgItemText( page, ID_PGM_LANGUAGE, p->text[3] );
        break;
    }
    case WRP_PAGE_SESSION: {
        PPROGDETAILS pd = prog_details( (WPProgram *)obj );
        top = group_start( &y );
        radio( page, &y, cx, "OS/2 Presentation Manager program", ID_SES_PM );
        radio( page, &y, cx, "OS/2 window", ID_SES_WINDOW );
        radio( page, &y, cx, "OS/2 full screen", ID_SES_FULL );
        group( page, top, &y, cx, "Session type" );
        top = group_start( &y );
        radio( page, &y, cx, "Start as opened", ID_SES_NORMAL );
        radio( page, &y, cx, "Start minimized", ID_SES_MIN );
        radio( page, &y, cx, "Start maximized", ID_SES_MAX );
        group( page, top, &y, cx, "Start" );
        p->value[0] = pd ? pd->progt.progc : PROG_DEFAULT;
        p->value[1] = pd ? pd->swpInitial.fl & ( SWP_MINIMIZE | SWP_MAXIMIZE ) : 0;
        if( pd ) SOMFree( pd );
        session_checks( page, (WPProgram *)obj );
        break;
    }
    case WRP_PAGE_VIEW:
        top = group_start( &y );
        radio( page, &y, cx, "Non-grid", ID_VIEW_ICON );
        radio( page, &y, cx, "Flowed", ID_VIEW_FLOWED );
        radio( page, &y, cx, "Non-flowed", ID_VIEW_NAME );
        group( page, top, &y, cx, "Format" );
        top = group_start( &y );
        radio( page, &y, cx, "Normal size", ID_VIEW_NORMAL );
        radio( page, &y, cx, "Small size", ID_VIEW_SMALL );
        radio( page, &y, cx, "Invisible", ID_VIEW_HIDDEN );
        group( page, top, &y, cx, "Icon display" );
        font_entry( page, &y, cx, obj, OPEN_CONTENTS, ID_VIEW_FONT, p->text[0] );
        /* Undo's: the format, and whether the icons were hidden. */
        p->value[0] = wrp_wps_folder_icon_format( obj );
        p->value[1] = ( _wpQueryFldrAttr( (WPFolder *)obj, OPEN_CONTENTS ) & CV_TEXT ) != 0;
        view_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_VIEW2:
        top = group_start( &y );
        radio( page, &y, cx, "Lines", ID_TREE_LINES );
        radio( page, &y, cx, "No lines", ID_TREE_NOLINES );
        group( page, top, &y, cx, "Tree view: line display" );
        top = group_start( &y );
        radio( page, &y, cx, "Normal size", ID_TREE_NORMAL );
        radio( page, &y, cx, "Small size", ID_TREE_SMALL );
        radio( page, &y, cx, "Invisible", ID_TREE_HIDDEN );
        group( page, top, &y, cx, "Tree view: icon display" );
        font_entry( page, &y, cx, obj, OPEN_TREE, ID_TREE_FONT, p->text[0] );
        p->value[0] = _wpQueryFldrAttr( (WPFolder *)obj, OPEN_TREE );
        tree_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_VIEW3:
        top = group_start( &y );
        radio( page, &y, cx, "Normal size", ID_DET_NORMAL );
        radio( page, &y, cx, "Small size", ID_DET_SMALL );
        group( page, top, &y, cx, "Details view: icon display" );
        font_entry( page, &y, cx, obj, OPEN_DETAILS, ID_DET_FONT, p->text[0] );
        p->value[0] = _wpQueryFldrAttr( (WPFolder *)obj, OPEN_DETAILS );
        details_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_INCLUDE:
        entry( page, &y, cx, "Include the names (e.g. *.TXT, *.C):", ID_INC_NAMES, CCHMAXPATH - 1 );
        wrp_wps_folder_include( obj, p->text[0], PAGE_TEXT_MAX );
        WinSetDlgItemText( page, ID_INC_NAMES, p->text[0] );
        /* Round eight S2: criteria over the details fields. */
        entry( page, &y, cx, "And with these details (e.g. Size > 1000):",
               ID_INC_CRITERIA, CCHMAXPATH - 1 );
        wrp_wps_folder_criteria( obj, p->text[1], PAGE_TEXT_MAX );
        WinSetDlgItemText( page, ID_INC_CRITERIA, p->text[1] );
        break;
    case WRP_PAGE_BACKGROUND: {
        PSZ   image = NULL;
        ULONG mode = 0, scale = 1, type = 0, i;
        LONG  color = USE_GLOBAL_COLOR;
        top = group_start( &y );
        radio( page, &y, cx, "Colour only", ID_BG_NONE );
        radio( page, &y, cx, "Image, normal", ID_BG_NORMAL );
        radio( page, &y, cx, "Image, tiled", ID_BG_TILED );
        radio( page, &y, cx, "Image, scaled", ID_BG_SCALED );
        radio( page, &y, cx, "Image, filling the view", ID_BG_FILLED );
        group( page, top, &y, cx, "Background" );
        entry( page, &y, cx, "Image file (a PNG or a .BMP):", ID_BG_FILE, CCHMAXPATH - 1 );
        list_box( page, &y, MARGIN, cx - 2 * MARGIN, "Colour:", ID_BG_COLORS );
        WinSendDlgItemMsg( page, ID_BG_COLORS, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( TR( "System colour" ) ) );
        for( i = 0; i < BG_COLORS; i++ )
            WinSendDlgItemMsg( page, ID_BG_COLORS, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( TR( bg_colors[i].name ) ) );
        _wpQueryFldrBackground( (WPFolder *)obj, &image, &mode, &scale, &type, &color );
        /* Undo's: the file, then mode | type << 8 | scale << 16, and the colour. */
        snprintf( p->text[0], PAGE_TEXT_MAX, "%s", image ? image : "" );
        p->value[0] = mode | type << 8 | scale << 16;
        p->value[1] = (ULONG)color;
        background_controls( page, (WPFolder *)obj );
        break;
    }
    case WRP_PAGE_FOLDERMENU:
        top = group_start( &y );
        radio( page, &y, cx, "As all folders", ID_FMENU_SYSTEM );
        radio( page, &y, cx, "Display", ID_FMENU_ON );
        radio( page, &y, cx, "Do not display", ID_FMENU_OFF );
        group( page, top, &y, cx, "Menu bar" );
        control( page, WC_BUTTON, TR( "Display a menu bar in all folders" ), BS_CHECKBOX, MARGIN, y - ROW_CY, cx - 2 * MARGIN,
                 ROW_CY, ID_FMENU_ALL );
        y -= ROW_CY;
        /* Undo's: the folder's setting and every folder's. */
        p->value[0] = wrp_wps_folder_menu_bar_setting( (WPFolder *)obj );
        p->value[1] = wrp_wps_folder_menu_bars();
        folder_menu_controls( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_ARCHIVE: {
        char  when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN], line[64];
        ULONG n, i, timeout;
        BOOL  create, recovery;
        control( page, WC_BUTTON, TR( "Create archive at each system restart" ), BS_CHECKBOX, MARGIN, y - ROW_CY,
                 cx - 2 * MARGIN, ROW_CY, ID_ARC_CREATE );
        y -= ROW_CY;
        control( page, WC_BUTTON, TR( "Display recovery choices at every system restart" ), BS_CHECKBOX, MARGIN, y - ROW_CY,
                 cx - 2 * MARGIN, ROW_CY, ID_ARC_RECOVERY );
        y -= ROW_CY + GROUP_GAP;
        entry( page, &y, cx, "Recovery choices wait (seconds):", ID_ARC_TIMEOUT, 3 );
        n = wrp_wps_archive_list( when );
        text_line( page, &y, cx, n ? TR( "Archives kept:" ) : TR( "No archive made yet." ), 0 );
        for( i = 0; i < n; i++ ) {
            snprintf( line, sizeof( line ), "  %lu: %s", (unsigned long)( i + 1 ), when[i] );
            text_line( page, &y, cx, line, ID_ARC_LIST + i );
        }
        /* Undo's: the two choices and the wait. */
        wrp_wps_archive_settings( &create, &recovery, &timeout );
        p->value[0] = (ULONG)create | (ULONG)recovery << 1;
        p->value[1] = timeout;
        archive_controls( page );
        break;
    }
    case WRP_PAGE_MENU: {
        LONG    half = ( cx - 3 * MARGIN ) / 2, row = y;
        HOBJECT *handles = (HOBJECT *)SOMMalloc( MENU_ALL_MAX * sizeof( HOBJECT ) );
        char ( *titles )[WRP_WPS_TITLE_SHOWN] = SOMMalloc( MENU_ALL_MAX * WRP_WPS_TITLE_SHOWN );
        ULONG   n = 0, i;
        list_box( page, &y, MARGIN, half, "Available programs:", ID_MENU_ALL );
        y = row;
        list_box( page, &y, 2 * MARGIN + half, half, "Open as:", ID_MENU_OWN );
        y -= ROW_CY + MARGIN / 2;
        control( page, WC_BUTTON, TR( "Add" ), BS_PUSHBUTTON, MARGIN, y, half, ROW_CY, ID_MENU_ADD );
        control( page, WC_BUTTON, TR( "Remove" ), BS_PUSHBUTTON, 2 * MARGIN + half, y, half, ROW_CY, ID_MENU_DEL );
        if( handles && titles ) n = wrp_wps_all_programs( handles, titles, MENU_ALL_MAX );
        for( i = 0; i < n; i++ ) {
            SHORT at = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, ID_MENU_ALL, LM_INSERTITEM, MPFROMSHORT( LIT_END ),
                                                               MPFROMP( titles[i] ) ) );
            if( at >= 0 ) WinSendDlgItemMsg( page, ID_MENU_ALL, LM_SETITEMHANDLE, MPFROMSHORT( at ), MPFROMLONG( handles[i] ) );
        }
        if( handles ) SOMFree( handles );
        if( titles ) SOMFree( titles );
        /* Undo's: the handles as they were. */
        p->value[0] = wrp_wps_menu_programs( obj, (HOBJECT *)p->text[0] );
        fill_menu( page, obj );
        break;
    }
    case WRP_PAGE_ASSOC: {
        LONG        half = ( cx - 3 * MARGIN ) / 2, row;
        ULONG       i;
        const char *t;
        PSZ         types = _wpQueryAssociationType( (WPProgram *)obj );
        PSZ         filters = _wpQueryAssociationFilter( (WPProgram *)obj );
        row = y;
        list_box( page, &y, MARGIN, half, "Available types:", ID_ASC_ALL );
        y = row;
        list_box( page, &y, 2 * MARGIN + half, half, "Current types:", ID_ASC_TYPES );
        y -= ROW_CY + MARGIN / 2;
        control( page, WC_BUTTON, TR( "Add" ), BS_PUSHBUTTON, MARGIN, y, half, ROW_CY, ID_ASC_TYPE_ADD );
        control( page, WC_BUTTON, TR( "Remove" ), BS_PUSHBUTTON, 2 * MARGIN + half, y, half, ROW_CY, ID_ASC_TYPE_DEL );
        y -= GROUP_GAP;
        entry( page, &y, cx, "New name filter:", ID_ASC_FILTER, CCHMAXPATH - 1 );
        list_box( page, &y, MARGIN, cx - 2 * MARGIN, "Current names:", ID_ASC_FILTERS );
        y -= ROW_CY + MARGIN / 2;
        control( page, WC_BUTTON, TR( "Add" ), BS_PUSHBUTTON, MARGIN, y, half, ROW_CY, ID_ASC_FILTER_ADD );
        control( page, WC_BUTTON, TR( "Remove" ), BS_PUSHBUTTON, 2 * MARGIN + half, y, half, ROW_CY, ID_ASC_FILTER_DEL );
        for( i = 0; ( t = wrp_wps_known_type( i ) ) != NULL; i++ )
            WinSendDlgItemMsg( page, ID_ASC_ALL, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( t ) );
        copy_items( p->text[0], PAGE_TEXT_MAX, types );
        copy_items( p->text[1], PAGE_TEXT_MAX, filters );
        fill_list( page, ID_ASC_TYPES, p->text[0] );
        fill_list( page, ID_ASC_FILTERS, p->text[1] );
        break;
    }
    case WRP_PAGE_SORT: {
        BOOL  always;
        LONG  third = ( cx - 2 * MARGIN ) / 3;
        /* The class whose fields it sorts by, the field, and the views
         * (round nine S5: the icon and tree views, the details view, or
         * both, as wpSetFldrSort's ulView). */
        y -= LABEL_CY;
        control( page, WC_STATIC, TR( "Sort class:" ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        y -= ROW_CY * 3;
        control( page, WC_LISTBOX, "", 0, MARGIN, y, cx - 2 * MARGIN, ROW_CY * 3, ID_SORT_CLASS );
        y -= LABEL_CY;
        control( page, WC_STATIC, TR( "Sort by:" ), SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        top = group_start( &y );
        y -= ROW_CY * 4;
        control( page, WC_LISTBOX, "", 0, MARGIN, y, cx - 2 * MARGIN, top - y, ID_SORT_LIST );
        y -= GROUP_GAP + ROW_CY;
        control( page, WC_BUTTON, TR( "Icon view" ), BS_RADIOBUTTON, MARGIN, y, third, ROW_CY, ID_SORT_VIEW_ICON );
        control( page, WC_BUTTON, TR( "Details view" ), BS_RADIOBUTTON, MARGIN + third, y, third, ROW_CY, ID_SORT_VIEW_DETAILS );
        control( page, WC_BUTTON, TR( "Both views" ), BS_RADIOBUTTON, MARGIN + 2 * third, y, third, ROW_CY, ID_SORT_VIEW_BOTH );
        check( page, ID_SORT_VIEW_BOTH, TRUE );
        y -= GROUP_GAP + ROW_CY;
        control( page, WC_BUTTON, TR( "Always maintain sort order" ), BS_CHECKBOX, MARGIN, y, cx - 2 * MARGIN, ROW_CY,
                 ID_SORT_ALWAYS );
        wrp_wps_folder_view_sort( (WPFolder *)obj, OPEN_CONTENTS, &p->value[0], &always );
        wrp_wps_folder_view_sort( (WPFolder *)obj, OPEN_DETAILS, &p->value[SORT_DETAILS], NULL );
        p->value[1] = always;
        snprintf( p->text[0], PAGE_TEXT_MAX, "%s", _somGetName( (SOMClass *)_wpQueryFldrSortClass( (WPFolder *)obj ) ) );
        fill_sort( page, (WPFolder *)obj );
        break;
    }
    }
}

/* The standard file dialog over icon files: the name chosen into `name`
 * (PAGE_TEXT_MAX), FALSE when cancelled. */
static BOOL pick_icon_file( HWND page, char *name )
{
    FILEDLG fd;
    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.fl = FDS_CENTER | FDS_OPEN_DIALOG;
    fd.pszTitle = TR( "Find an icon" );
    strcpy( fd.szFullFile, "*.ICO" );
    if( !WinFileDlg( HWND_DESKTOP, page, &fd ) || fd.lReturn != DID_OK ) return( FALSE );
    strncpy( name, fd.szFullFile, PAGE_TEXT_MAX - 1 );
    name[PAGE_TEXT_MAX - 1] = '\0';
    return( TRUE );
}

/* Undo (`undo`) or Default. */
static void reset_page( HWND page, WrpPage *p, BOOL undo )
{
    WPObject *obj = p->obj;
    switch( p->kind ) {
    case WRP_PAGE_GENERAL: {
        PSZ title = undo ? (PSZ)p->text[0] : _wpclsQueryTitle( (M_WPObject *)_somGetClass( obj ) );
        ULONG style = _wpQueryStyle( obj ) & ~OBJSTYLE_TEMPLATE;
        if( title && title[0] ) _wpSetTitle( obj, title );
        WinSetDlgItemText( page, ID_GEN_TITLE, wrp_wps_shown_title( obj ) );
        _wpSetStyle( obj, undo && p->value[0] ? style | OBJSTYLE_TEMPLATE : style );
        check( page, ID_GEN_TEMPLATE, undo && p->value[0] );
        /* The icon file it started with (an icon not from a file, as from
         * ICONRESOURCE=, kept when the file did not change), or the
         * class's icon; the entry after it, so its EN_CHANGE finds the
         * file set. */
        if( !undo || strcmp( wrp_wps_icon_file( obj ), p->text[1] ) ) wrp_wps_set_icon_file( obj, undo ? p->text[1] : "" );
        WinSetDlgItemText( page, ID_GEN_ICONFILE, wrp_wps_icon_file( obj ) );
        WinInvalidateRect( page, NULL, FALSE );
        break;
    }
    case WRP_PAGE_FILE1:
        set_ea_text( obj, ".SUBJECT", undo ? p->text[0] : "", FALSE );
        WinSetDlgItemText( page, ID_FILE_SUBJECT, undo ? p->text[0] : "" );
        break;
    case WRP_PAGE_FILE2:
        break;
    case WRP_PAGE_FILE3:
        /* Default clears the comments and key phrases; the flags and the
         * history stay as they are. */
        set_ea_text( obj, ".COMMENTS", undo ? p->text[0] : "", TRUE );
        WinSetDlgItemText( page, ID_FILE_COMMENTS, undo ? p->text[0] : "" );
        if( !p->value[KEYS_KEPT] ) {
            set_key_phrases( obj, undo ? p->text[1] : "" );
            WinSetDlgItemText( page, ID_FILE_KEYS, undo ? p->text[1] : "" );
        }
        if( undo ) _wpSetAttr( (WPFileSystem *)obj, p->value[0] );
        attr_checks( page, obj );
        break;
    case WRP_PAGE_WINDOW:
        _wpSetButtonAppearance( obj, undo ? p->value[0] : DEFAULTBUTTON );
        _wpSetMinWindow( obj, undo ? p->value[1] : MINWIN_DEFAULT );
        _wpSetConcurrentView( obj, undo ? p->value[2] : CCVIEW_DEFAULT );
        window_checks( page, obj );
        break;
    case WRP_PAGE_PROGRAM:
        /* Default: no parameters, no working directory and no language of
         * its own; the program stays. */
        if( undo ) set_prog( (WPProgram *)obj, ID_PGM_EXE, p->text[0] );
        set_prog( (WPProgram *)obj, ID_PGM_PARAMS, undo ? p->text[1] : "" );
        set_prog( (WPProgram *)obj, ID_PGM_DIR, undo ? p->text[2] : "" );
        set_language( (WPProgram *)obj, undo ? p->text[3] : "" );
        if( undo ) WinSetDlgItemText( page, ID_PGM_EXE, p->text[0] );
        WinSetDlgItemText( page, ID_PGM_PARAMS, undo ? p->text[1] : "" );
        WinSetDlgItemText( page, ID_PGM_DIR, undo ? p->text[2] : "" );
        WinSetDlgItemText( page, ID_PGM_LANGUAGE, undo ? p->text[3] : "" );
        break;
    case WRP_PAGE_SORT:
        /* The class first: the fields are its. */
        _wpSetFldrSortClass( (WPFolder *)obj, (M_WPObject *)( undo ? sort_class_named( (WPFolder *)obj, p->text[0] ) : _WPFileSystem ) );
        wrp_wps_set_folder_view_sort( (WPFolder *)obj, OPEN_CONTENTS, undo ? p->value[0] : 0, undo ? (BOOL)p->value[1] : FALSE );
        wrp_wps_set_folder_view_sort( (WPFolder *)obj, OPEN_DETAILS, undo ? p->value[SORT_DETAILS] : 0,
                                      undo ? (BOOL)p->value[1] : FALSE );
        fill_sort( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_SESSION:
        /* Default: the session the program asks for, started as it
         * opens. */
        set_session( (WPProgram *)obj, undo ? p->value[0] : PROG_DEFAULT, undo ? p->value[1] : 0 );
        session_checks( page, (WPProgram *)obj );
        break;
    case WRP_PAGE_ASSOC:
        /* Default: associated with nothing. */
        _wpSetAssociationType( (WPProgram *)obj, undo ? p->text[0] : (PSZ)"" );
        _wpSetAssociationFilter( (WPProgram *)obj, undo ? p->text[1] : (PSZ)"" );
        fill_list( page, ID_ASC_TYPES, undo ? p->text[0] : (PSZ)"" );
        fill_list( page, ID_ASC_FILTERS, undo ? p->text[1] : (PSZ)"" );
        break;
    case WRP_PAGE_VIEW:
        /* Default: non-grid, normal icons, the system's font. */
        _wpSetFldrAttr( (WPFolder *)obj, undo ? p->value[0] : CV_ICON, OPEN_CONTENTS );
        if( undo && p->value[1] ) _wpSetFldrAttr( (WPFolder *)obj, CV_TEXT | ( p->value[0] & CV_FLOW ), OPEN_CONTENTS );
        wrp_wps_set_folder_font( obj, OPEN_CONTENTS, undo ? p->text[0] : "" );
        WinSetDlgItemText( page, ID_VIEW_FONT, undo ? p->text[0] : (PSZ)"" );
        view_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_VIEW2:
        /* Default: lines, normal icons (the Reference's TREEVIEW=). */
        _wpSetFldrAttr( (WPFolder *)obj, undo ? p->value[0] : CV_TREE | CV_ICON | CA_TREELINE, OPEN_TREE );
        wrp_wps_set_folder_font( obj, OPEN_TREE, undo ? p->text[0] : "" );
        WinSetDlgItemText( page, ID_TREE_FONT, undo ? p->text[0] : (PSZ)"" );
        tree_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_VIEW3:
        /* Default: small icons (the Reference's DETAILSVIEW=). */
        _wpSetFldrAttr( (WPFolder *)obj, undo ? p->value[0] : CV_DETAIL | CA_DETAILSVIEWTITLES | CV_MINI, OPEN_DETAILS );
        wrp_wps_set_folder_font( obj, OPEN_DETAILS, undo ? p->text[0] : "" );
        WinSetDlgItemText( page, ID_DET_FONT, undo ? p->text[0] : (PSZ)"" );
        details_checks( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_INCLUDE:
        /* Default: every object. */
        wrp_wps_set_folder_include( obj, undo ? p->text[0] : "" );
        WinSetDlgItemText( page, ID_INC_NAMES, undo ? p->text[0] : (PSZ)"" );
        wrp_wps_set_folder_criteria( obj, undo ? p->text[1] : "" );
        WinSetDlgItemText( page, ID_INC_CRITERIA, undo ? p->text[1] : (PSZ)"" );
        break;
    case WRP_PAGE_BACKGROUND:
        /* Default: the system's colour, no image (the desktop's own
         * picture again, ADR-0208). */
        if( undo ) _wpSetFldrBackground( (WPFolder *)obj, p->text[0], p->value[0] & 0xFF, p->value[0] >> 16,
                                         ( p->value[0] >> 8 ) & 0xFF, (LONG)p->value[1] );
        else wrp_wps_default_folder_background( obj );
        background_controls( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_FOLDERMENU:
        /* Default: as all folders, which show none. */
        _wpSetMenuBarVisibility( (WPFolder *)obj, undo ? p->value[0] : MENUBAR_DEFAULT );
        wrp_wps_set_folder_menu_bars( undo && p->value[1] );
        folder_menu_controls( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_ARCHIVE:
        /* Default: no archives, no recovery choices, the usual wait. */
        wrp_wps_set_archive_settings( undo && ( p->value[0] & 1 ), undo && ( p->value[0] & 2 ),
                                      undo ? p->value[1] : WRP_WPS_ARCHIVE_TIMEOUT );
        archive_controls( page );
        break;
    case WRP_PAGE_MENU:
        /* Default: no program of its own. */
        wrp_wps_set_menu_programs( obj, (const HOBJECT *)p->text[0], undo ? p->value[0] : 0 );
        fill_menu( page, obj );
        break;
    }
}

/* A View page's font typed: taken once it is a font name (or empty). */
static void font_changed( HWND page, WPObject *obj, ULONG view, ULONG id )
{
    char text[FONT_ENTRY_MAX + 1], now[FONT_ENTRY_MAX + 1];
    WinQueryDlgItemText( page, id, sizeof( text ), text );
    wrp_wps_folder_font( obj, view, now, sizeof( now ) );
    if( strcmp( now, text ) != 0 ) wrp_wps_set_folder_font( obj, view, text );
}

static void page_control( HWND page, WrpPage *p, ULONG id, ULONG code )
{
    WPObject *obj = p->obj;
    char      text[PAGE_TEXT_MAX];
    switch( p->kind ) {
    case WRP_PAGE_GENERAL:
        /* The template flag as it is clicked; the title as it is typed
         * (an empty one is not taken). */
        if( id == ID_GEN_TEMPLATE && code == BN_CLICKED ) {
            ULONG style = _wpQueryStyle( obj ) ^ OBJSTYLE_TEMPLATE;
            _wpSetStyle( obj, style );
            check( page, ID_GEN_TEMPLATE, ( style & OBJSTYLE_TEMPLATE ) != 0 );
            return;
        }
        /* Find... picks an icon file into the entry; the entry's name is
         * taken when it names a file with an icon (or is emptied). */
        if( id == ID_GEN_FIND && code == BN_CLICKED ) {
            if( !pick_icon_file( page, text ) ) return;
            WinSetDlgItemText( page, ID_GEN_ICONFILE, text );
            /* Taken as if typed: setting the text sends no EN_CHANGE. */
            id = ID_GEN_ICONFILE;
            code = EN_CHANGE;
        }
        if( id == ID_GEN_ICONFILE && code == EN_CHANGE ) {
            WinQueryDlgItemText( page, ID_GEN_ICONFILE, sizeof( text ), text );
            if( strcmp( text, wrp_wps_icon_file( obj ) ) && wrp_wps_set_icon_file( obj, text ) ) {
                WinInvalidateRect( page, NULL, FALSE );
            }
            return;
        }
        if( id != ID_GEN_TITLE || code != EN_CHANGE ) return;
        WinQueryDlgItemText( page, ID_GEN_TITLE, sizeof( text ), text );
        /* The title as it is shown is no new one: it would name a folder
         * on the disk by its translation. Typed again after another, the
         * one the page began with is the object's own of then. */
        if( !text[0] || !strcmp( text, wrp_wps_shown_title( obj ) ) ) return;
        if( !strcmp( text, p->text[2] ) ) strcpy( text, p->text[0] );
        if( !_wpQueryTitle( obj ) || strcmp( text, _wpQueryTitle( obj ) ) ) _wpSetTitle( obj, text );
        break;
    case WRP_PAGE_FILE1:
    case WRP_PAGE_FILE3:
        /* The subject and comments as they are typed; the flags as they
         * are clicked. */
        if( ( id == ID_FILE_SUBJECT || id == ID_FILE_COMMENTS ) && code == EN_CHANGE ) {
            WinQueryDlgItemText( page, id, sizeof( text ), text );
            set_ea_text( obj, id == ID_FILE_SUBJECT ? ".SUBJECT" : ".COMMENTS", text, id == ID_FILE_COMMENTS );
        } else if( id == ID_FILE_KEYS && code == EN_CHANGE && !p->value[KEYS_KEPT] ) {
            WinQueryDlgItemText( page, id, sizeof( text ), text );
            set_key_phrases( obj, text );
        } else if( id == ID_FILE_HISTORY_ADD && code == BN_CLICKED ) {
            /* The entry added and listed, the field emptied; a failure
             * sounds and keeps the text. */
            WinQueryDlgItemText( page, ID_FILE_HISTORY_NEW, sizeof( text ), text );
            if( add_history( obj, text ) ) {
                HWND list = WinWindowFromID( page, ID_FILE_HISTORY );
                WinSendMsg( list, LM_DELETEALL, 0, 0 );
                ea_entries( obj, ".HISTORY", history_item, &list, NULL );
                WinSetDlgItemText( page, ID_FILE_HISTORY_NEW, "" );
            } else {
                WinAlarm( HWND_DESKTOP, WA_ERROR );
            }
        } else if( id >= ID_FILE_ARCHIVED && id <= ID_FILE_SYSTEM && code == BN_CLICKED ) {
            static const ULONG bits[] = { FILE_ARCHIVED, FILE_READONLY, FILE_HIDDEN, FILE_SYSTEM };
            _wpSetAttr( (WPFileSystem *)obj, _wpQueryAttr( (WPFileSystem *)obj ) ^ bits[id - ID_FILE_ARCHIVED] );
            attr_checks( page, obj );
        }
        break;
    case WRP_PAGE_WINDOW:
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_WIN_HIDEBTN:    _wpSetButtonAppearance( obj, HIDEBUTTON ); break;
        case ID_WIN_MINBTN:     _wpSetButtonAppearance( obj, MINBUTTON ); break;
        case ID_WIN_MINHIDE:    _wpSetMinWindow( obj, MINWIN_HIDDEN ); break;
        case ID_WIN_MINVIEWER:  _wpSetMinWindow( obj, MINWIN_VIEWER ); break;
        case ID_WIN_MINDESKTOP: _wpSetMinWindow( obj, MINWIN_DESKTOP ); break;
        case ID_WIN_EXISTING:   _wpSetConcurrentView( obj, CCVIEW_OFF ); break;
        case ID_WIN_NEW:        _wpSetConcurrentView( obj, CCVIEW_ON ); break;
        default:                return;
        }
        window_checks( page, obj );
        break;
    case WRP_PAGE_PROGRAM:
        if( code != EN_CHANGE || id < ID_PGM_EXE || id > ID_PGM_LANGUAGE ) return;
        WinQueryDlgItemText( page, id, sizeof( text ), text );
        if( id == ID_PGM_LANGUAGE ) set_language( (WPProgram *)obj, text );
        else set_prog( (WPProgram *)obj, id, text );
        break;
    case WRP_PAGE_SESSION:
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_SES_PM:     set_session( (WPProgram *)obj, PROG_PM, SESSION_KEEP ); break;
        case ID_SES_WINDOW: set_session( (WPProgram *)obj, PROG_WINDOWABLEVIO, SESSION_KEEP ); break;
        case ID_SES_FULL:   set_session( (WPProgram *)obj, PROG_FULLSCREEN, SESSION_KEEP ); break;
        case ID_SES_NORMAL: set_session( (WPProgram *)obj, SESSION_KEEP, 0 ); break;
        case ID_SES_MIN:    set_session( (WPProgram *)obj, SESSION_KEEP, SWP_MINIMIZE ); break;
        case ID_SES_MAX:    set_session( (WPProgram *)obj, SESSION_KEEP, SWP_MAXIMIZE ); break;
        default:            return;
        }
        session_checks( page, (WPProgram *)obj );
        break;
    case WRP_PAGE_VIEW: {
        ULONG attr = wrp_wps_folder_icon_format( obj ), mini = attr & CV_MINI;
        BOOL  hidden = ( _wpQueryFldrAttr( (WPFolder *)obj, OPEN_CONTENTS ) & CV_TEXT ) != 0;
        if( id == ID_VIEW_FONT ) {
            if( code == EN_CHANGE ) font_changed( page, obj, OPEN_CONTENTS, id );
            return;
        }
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_VIEW_ICON:   attr = CV_ICON | mini; break;
        case ID_VIEW_FLOWED: attr = CV_NAME | CV_FLOW | mini; break;
        case ID_VIEW_NAME:   attr = CV_NAME | mini; break;
        case ID_VIEW_NORMAL: attr &= ~(ULONG)CV_MINI; hidden = FALSE; break;
        case ID_VIEW_SMALL:  attr |= CV_MINI; hidden = FALSE; break;
        case ID_VIEW_HIDDEN: hidden = TRUE; break;
        default:             return;
        }
        /* The format kept while the icons are hidden. */
        _wpSetFldrAttr( (WPFolder *)obj, attr, OPEN_CONTENTS );
        if( hidden ) _wpSetFldrAttr( (WPFolder *)obj, CV_TEXT | ( attr & CV_FLOW ), OPEN_CONTENTS );
        view_checks( page, (WPFolder *)obj );
        break;
    }
    case WRP_PAGE_VIEW2: {
        ULONG attr = _wpQueryFldrAttr( (WPFolder *)obj, OPEN_TREE );
        if( id == ID_TREE_FONT ) {
            if( code == EN_CHANGE ) font_changed( page, obj, OPEN_TREE, id );
            return;
        }
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_TREE_LINES:   attr |= CA_TREELINE; break;
        case ID_TREE_NOLINES: attr &= ~(ULONG)CA_TREELINE; break;
        case ID_TREE_NORMAL:  attr = ( attr & ~(ULONG)( CV_TEXT | CV_MINI ) ) | CV_ICON; break;
        case ID_TREE_SMALL:   attr = ( attr & ~(ULONG)CV_TEXT ) | CV_ICON | CV_MINI; break;
        case ID_TREE_HIDDEN:  attr = ( attr & ~(ULONG)( CV_ICON | CV_MINI ) ) | CV_TEXT; break;
        default:              return;
        }
        _wpSetFldrAttr( (WPFolder *)obj, attr, OPEN_TREE );
        tree_checks( page, (WPFolder *)obj );
        break;
    }
    case WRP_PAGE_VIEW3: {
        ULONG attr = _wpQueryFldrAttr( (WPFolder *)obj, OPEN_DETAILS );
        if( id == ID_DET_FONT ) {
            if( code == EN_CHANGE ) font_changed( page, obj, OPEN_DETAILS, id );
            return;
        }
        if( code != BN_CLICKED || ( id != ID_DET_NORMAL && id != ID_DET_SMALL ) ) return;
        _wpSetFldrAttr( (WPFolder *)obj, id == ID_DET_SMALL ? attr | CV_MINI : attr & ~(ULONG)CV_MINI, OPEN_DETAILS );
        details_checks( page, (WPFolder *)obj );
        break;
    }
    case WRP_PAGE_INCLUDE:
        if( ( id != ID_INC_NAMES && id != ID_INC_CRITERIA ) || code != EN_CHANGE ) return;
        WinQueryDlgItemText( page, id, sizeof( text ), text );
        {
            char now[CCHMAXPATH];
            if( id == ID_INC_NAMES ) {
                wrp_wps_folder_include( obj, now, sizeof( now ) );
                if( strcmp( now, text ) != 0 ) wrp_wps_set_folder_include( obj, text );
            } else {
                /* Taken once it reads as criteria (half-typed text is
                 * left until then). */
                wrp_wps_folder_criteria( obj, now, sizeof( now ) );
                if( strcmp( now, text ) != 0 ) wrp_wps_set_folder_criteria( obj, text );
            }
        }
        break;
    case WRP_PAGE_BACKGROUND:
        if( code == BN_CLICKED && ( ( id >= ID_BG_NONE && id <= ID_BG_SCALED ) || id == ID_BG_FILLED ) )
            background_apply( page, (WPFolder *)obj, id );
        else if( ( id == ID_BG_FILE && code == EN_CHANGE ) || ( id == ID_BG_COLORS && code == LN_SELECT ) )
            background_apply( page, (WPFolder *)obj, 0 );
        break;
    case WRP_PAGE_FOLDERMENU:
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_FMENU_SYSTEM: _wpSetMenuBarVisibility( (WPFolder *)obj, MENUBAR_DEFAULT ); break;
        case ID_FMENU_ON:     _wpSetMenuBarVisibility( (WPFolder *)obj, MENUBAR_ON ); break;
        case ID_FMENU_OFF:    _wpSetMenuBarVisibility( (WPFolder *)obj, MENUBAR_OFF ); break;
        case ID_FMENU_ALL:    wrp_wps_set_folder_menu_bars( !wrp_wps_folder_menu_bars() ); break;
        default:              return;
        }
        folder_menu_controls( page, (WPFolder *)obj );
        break;
    case WRP_PAGE_ARCHIVE:
        if( code == BN_CLICKED && ( id == ID_ARC_CREATE || id == ID_ARC_RECOVERY ) ) {
            BOOL  create, recovery;
            ULONG timeout;
            wrp_wps_archive_settings( &create, &recovery, &timeout );
            if( id == ID_ARC_CREATE ) create = !create;
            else recovery = !recovery;
            wrp_wps_set_archive_settings( create, recovery, timeout );
            archive_controls( page );
        } else if( id == ID_ARC_TIMEOUT && code == EN_CHANGE ) {
            archive_timeout_typed( page );
        }
        break;
    case WRP_PAGE_MENU: {
        ULONG from = id == ID_MENU_ADD ? ID_MENU_ALL : ID_MENU_OWN;
        SHORT sel;
        HOBJECT h;
        if( code != BN_CLICKED || ( id != ID_MENU_ADD && id != ID_MENU_DEL ) ) return;
        sel = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, from, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        if( sel == (SHORT)LIT_NONE ) return;
        h = (HOBJECT)LONGFROMMR( WinSendDlgItemMsg( page, from, LM_QUERYITEMHANDLE, MPFROMSHORT( sel ), 0 ) );
        if( h ) change_menu( page, obj, id == ID_MENU_ADD ? h : 0, id == ID_MENU_DEL ? h : 0 );
        break;
    }
    case WRP_PAGE_ASSOC: {
        SHORT sel;
        ULONG list;
        if( code != BN_CLICKED ) return;
        switch( id ) {
        case ID_ASC_TYPE_ADD:
            sel = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, ID_ASC_ALL, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            if( sel == (SHORT)LIT_NONE ) return;
            text[0] = '\0';
            WinSendDlgItemMsg( page, ID_ASC_ALL, LM_QUERYITEMTEXT, MPFROM2SHORT( sel, sizeof( text ) ), MPFROMP( text ) );
            if( !text[0] || list_has( page, ID_ASC_TYPES, text ) ) return;
            if( !add_item( page, ID_ASC_TYPES, text ) ) return;
            break;
        case ID_ASC_TYPE_DEL:
        case ID_ASC_FILTER_DEL:
            list = id == ID_ASC_TYPE_DEL ? ID_ASC_TYPES : ID_ASC_FILTERS;
            sel = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            if( sel == (SHORT)LIT_NONE ) return;
            WinSendDlgItemMsg( page, list, LM_DELETEITEM, MPFROMSHORT( sel ), 0 );
            break;
        case ID_ASC_FILTER_ADD:
            WinQueryDlgItemText( page, ID_ASC_FILTER, sizeof( text ), text );
            /* A filter holds no comma: the list's separator. */
            if( !text[0] || strchr( text, ',' ) || list_has( page, ID_ASC_FILTERS, text ) ) return;
            if( !add_item( page, ID_ASC_FILTERS, text ) ) return;
            WinSetDlgItemText( page, ID_ASC_FILTER, "" );
            break;
        default:
            return;
        }
        store_assoc( page, (WPProgram *)obj );
        break;
    }
    case WRP_PAGE_SORT: {
        ULONG index, view = sort_view( page );
        BOOL  always;
        wrp_wps_folder_view_sort( (WPFolder *)obj, view, &index, &always );
        if( filling_sort && code == LN_SELECT ) return;
        if( id == ID_SORT_CLASS && code == LN_SELECT ) {
            SOMClass *classes[WRP_WPS_SORT_CLASSES_MAX];
            ULONG     n = wrp_wps_sort_classes( (WPFolder *)obj, classes, WRP_WPS_SORT_CLASSES_MAX );
            LONG sel = LONGFROMMR( WinSendDlgItemMsg( page, ID_SORT_CLASS, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            if( sel < 0 || (ULONG)sel >= n || classes[sel] == (SOMClass *)_wpQueryFldrSortClass( (WPFolder *)obj ) ) return;
            _wpSetFldrSortClass( (WPFolder *)obj, (M_WPObject *)classes[sel] );
            fill_sort( page, (WPFolder *)obj );
        } else if( id == ID_SORT_LIST && code == LN_SELECT ) {
            LONG sel = LONGFROMMR( WinSendDlgItemMsg( page, ID_SORT_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            ULONG details;
            wrp_wps_folder_view_sort( (WPFolder *)obj, OPEN_DETAILS, &details, NULL );
            /* Both views: a field the details view lacks is set on both. */
            if( sel < 0 || ( (ULONG)sel == index && ( view != 0 || (ULONG)sel == details ) ) ) return;
            wrp_wps_set_folder_view_sort( (WPFolder *)obj, view, (ULONG)sel, always );
        } else if( id >= ID_SORT_VIEW_ICON && id <= ID_SORT_VIEW_BOTH && code == BN_CLICKED ) {
            check( page, ID_SORT_VIEW_ICON, id == ID_SORT_VIEW_ICON );
            check( page, ID_SORT_VIEW_DETAILS, id == ID_SORT_VIEW_DETAILS );
            check( page, ID_SORT_VIEW_BOTH, id == ID_SORT_VIEW_BOTH );
            fill_sort( page, (WPFolder *)obj );
        } else if( id == ID_SORT_ALWAYS && code == BN_CLICKED ) {
            wrp_wps_set_folder_view_sort( (WPFolder *)obj, view, index, !always );
            check( page, ID_SORT_ALWAYS, !always );
        }
        break;
    }
    }
}

static MRESULT EXPENTRY page_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WrpPage *p = (WrpPage *)WinQueryWindowPtr( hwnd, QW_PAGE_DATA );
    /* Its object freed on another thread: the page asks nothing of it,
     * and frees only its own data when it goes. */
    if( p && msg != WM_DESTROY && wrp_wps_view_orphaned( hwnd ) ) p = 0;
    switch( msg ) {
    case WM_CONTROL:
        if( p ) page_control( hwnd, p, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ) );
        return( 0 );
    case WM_COMMAND:
        if( p && ( SHORT1FROMMP( mp1 ) == WPSETTINGS_UNDO || SHORT1FROMMP( mp1 ) == WPSETTINGS_DEFAULT ) ) {
            reset_page( hwnd, p, SHORT1FROMMP( mp1 ) == WPSETTINGS_UNDO );
        } else if( p && ( p->kind == WRP_PAGE_ASSOC || p->kind == WRP_PAGE_MENU || p->kind == WRP_PAGE_GENERAL
                          || p->kind == WRP_PAGE_FILE3 ) ) {
            /* The Association and Menu pages' push buttons (Add, Remove),
             * the General page's Find..., File 3's history Add. */
            page_control( hwnd, p, SHORT1FROMMP( mp1 ), BN_CLICKED );
        }
        return( 0 );
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_DIALOGBACKGROUND );
        /* The General page shows the object's icon right of its label. */
        if( p && p->kind == WRP_PAGE_GENERAL ) {
            RECTL r;
            WinQueryWindowRect( hwnd, &r );
            WinDrawPointer( hps, MARGIN + ICON_CX, r.yTop - MARGIN - 2 * LABEL_CY - ROW_CY - GROUP_GAP - ICON_CX,
                            _wpQueryIcon( p->obj ), DRAW_NORMAL );
        }
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_DESTROY:
        if( p ) SOMFree( p );
        WinSetWindowULong( hwnd, QW_PAGE_DATA, 0 );
        break;
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The size of the object's class's pages in pels (from dialog units). */
static void page_size( WPObject *obj, HWND nb, PLONG cx, PLONG cy )
{
    SIZEL  s;
    POINTL pt;
    _wpclsQuerySettingsPageSize( (M_WPObject *)_somGetClass( obj ), &s );
    pt.x = s.cx;
    pt.y = s.cy;
    WinMapDlgPoints( nb, &pt, 1, TRUE );
    *cx = pt.x;
    *cy = pt.y;
}

ULONG wrp_wps_add_page( WPObject *obj, HWND nb, ULONG kind )
{
    PAGEINFO pi;
    WrpPage *p;
    HWND     page;
    LONG     cx, cy;
    ULONG    id;
    if( !nb || kind >= WRP_PAGE_KINDS || !( p = (WrpPage *)SOMMalloc( sizeof( *p ) ) ) ) return( 0 );
    memset( p, 0, sizeof( *p ) );
    p->obj = obj;
    p->kind = kind;
    page_size( obj, nb, &cx, &cy );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), PAGE_CLASS, page_proc, 0, PAGE_WORDS );
    if( !( page = WinCreateWindow( nb, PAGE_CLASS, "", 0, 0, 0, cx, cy, nb, HWND_TOP, 0, NULL, NULL ) ) ) {
        SOMFree( p );
        return( 0 );
    }
    WinSetWindowPtr( page, QW_PAGE_DATA, p );
    build_page( page, p, cx, cy );
    memset( &pi, 0, sizeof( pi ) );
    pi.cb = sizeof( pi );
    pi.hwndPage = page;
    /* File's pages 2 and 3 go under its tab, as do View's. */
    pi.usPageStyleFlags = ( kind == WRP_PAGE_FILE2 || kind == WRP_PAGE_FILE3 || kind == WRP_PAGE_VIEW2 || kind == WRP_PAGE_VIEW3
                            ? BKA_MINOR : BKA_MAJOR ) | BKA_AUTOPAGESIZE;
    pi.usPageInsertFlags = BKA_FIRST;
    pi.usSettingsFlags = SETTINGS_PAGE_NUMBERS;
    pi.pszName = TR( kinds[kind].name );
    pi.idDefaultHelpPanel = (USHORT)kinds[kind].help;
    pi.pszHelpLibraryName = WRP_WPS_HELP_LIBRARY;
    if( !( id = _wpInsertSettingsPage( obj, nb, &pi ) ) ) WinDestroyWindow( page );
    return( id );
}

/* ---- The view ---- */

static MRESULT EXPENTRY view_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPObject *obj = (WPObject *)WinQueryWindowPtr( hwnd, QW_VIEW_OBJ );
    /* Its object freed on another thread: nothing of it is asked. */
    if( obj && wrp_wps_view_orphaned( hwnd ) ) obj = 0;
    switch( msg ) {
    case WM_SIZE:
        WinSetWindowPos( WinWindowFromID( hwnd, WRP_SETTINGS_NOTEBOOK ), HWND_TOP, 0, 0, SHORT1FROMMP( mp2 ),
                         SHORT2FROMMP( mp2 ), SWP_MOVE | SWP_SIZE );
        return( 0 );
    case WM_COMMAND:
        /* A notebook without pages: Help is the object's. */
        if( obj && SHORT1FROMMP( mp1 ) == WPSETTINGS_HELP ) {
            ULONG panel;
            char  lib[CCHMAXPATH];
            if( _wpQueryDefaultHelp( obj, &panel, lib ) ) _wpDisplayHelp( obj, panel, lib );
        }
        return( 0 );
    case WM_CLOSE: {
        HWND     frame = WinQueryWindow( hwnd, QW_PARENT );
        PUSEITEM u = NULL;
        while( obj && ( u = _wpFindUseItem( obj, USAGE_OPENVIEW, u ) ) != NULL ) {
            if( (HWND)( (PVIEWITEM)( u + 1 ) )->handle == frame ) {
                _wpDeleteFromObjUseList( obj, u );
                _wpFreeMem( obj, (PBYTE)u );
                break;
            }
        }
        WinDestroyWindow( frame );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

HWND wrp_wps_open_settings( WPObject *obj )
{
    ULONG     fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_SHELLPOSITION | FCF_TASKLIST;
    HWND      frame, client, nb;
    PUSEITEM  u;
    PVIEWITEM v;
    RECTL     r;
    LONG      cx, cy;
    int       i;
    NOTEBOOKBUTTON shown[BUTTONS];
    if( _wpQueryStyle( obj ) & OBJSTYLE_NOSETTINGS ) return( NULLHANDLE );
    fl |= wrp_wps_view_buttons( obj );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), VIEW_CLASS, view_proc, CS_SIZEREDRAW, VIEW_WORDS );
    if( !( frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, VIEW_CLASS, "", 0, NULLHANDLE, 0, &client ) ) ) {
        return( NULLHANDLE );
    }
    WinSetWindowPtr( client, QW_VIEW_OBJ, obj );
    nb = WinCreateWindow( client, WC_NOTEBOOK, "", WS_VISIBLE | BKS_TABBEDDIALOG | BKS_BUTTONAREA, 0, 0, MEASURE_CX, MEASURE_CY, client,
                          HWND_TOP, WRP_SETTINGS_NOTEBOOK, NULL, NULL );
    u = (PUSEITEM)_wpAllocMem( obj, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
    if( !nb || !u ) {
        if( u ) _wpFreeMem( obj, (PBYTE)u );
        WinDestroyWindow( frame );
        return( NULLHANDLE );
    }
    memcpy( shown, buttons, sizeof( shown ) );
    for( i = 0; i < BUTTONS; i++ ) shown[i].pszText = TR( shown[i].pszText );
    WinSendMsg( nb, BKM_SETNOTEBOOKBUTTONS, MPFROMLONG( BUTTONS ), MPFROMP( shown ) );
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = OPEN_SETTINGS;
    v->handle = frame;
    _wpAddToObjUseList( obj, u );
    _wpRegisterView( obj, frame, TR( VIEW_TITLE ) );
    wrp_wps_view_frame( obj, frame );
    _wpAddSettingsPages( obj, nb );
    /* The first page on top (a page inserted in front of the top one does
     * not turn the notebook). */
    WinSendMsg( nb, BKM_TURNTOPAGE, WinSendMsg( nb, BKM_QUERYPAGEID, 0, MPFROM2SHORT( BKA_FIRST, 0 ) ), 0 );
    /* The frame around a notebook whose page area has the pages' size
     * (the notebook measured at MEASURE_CX x MEASURE_CY). */
    page_size( obj, nb, &cx, &cy );
    r.xLeft = r.yBottom = 0;
    r.xRight = cx;
    r.yTop = cy;
    WinSendMsg( nb, BKM_CALCPAGERECT, MPFROMP( &r ), MPFROMLONG( FALSE ) );
    WinSetWindowPos( nb, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_MOVE | SWP_SIZE );
    r.xRight -= r.xLeft;
    r.yTop -= r.yBottom;
    r.xLeft = r.yBottom = 0;
    WinCalcFrameRect( frame, &r, FALSE );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE );
    WinShowWindow( frame, TRUE );
    return( frame );
}
