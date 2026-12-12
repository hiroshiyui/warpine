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
/* The longest text a built-in page keeps for Undo, its NUL included. */
#define PAGE_TEXT_MAX     512

/* The controls' IDs. */
#define ID_GEN_TITLE      100
#define ID_GEN_TEMPLATE   101
#define ID_GEN_PACKAGE    102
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
#define ID_SORT_LIST      400
#define ID_SORT_ALWAYS    401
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
#define ID_FILE_SYSTEM    524
/* The longest subject (TODO(unverified): Warpine's bound). */
#define SUBJECT_MAX       40

/* WinDrawPointer's plain drawing (DP_NORMAL). */
#define DRAW_NORMAL       0

static NOTEBOOKBUTTON buttons[3] = {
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
};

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
    /* The list is shared by the process's threads: read and changed in a
     * critical section. */
    DosEnterCritSec();
    link = &view_frames;
    while( *link && ( *link )->frame != hwnd ) link = &( *link )->next;
    f = *link;
    if( f && msg == WM_DESTROY ) *link = f->next;
    old = f ? f->old : 0;
    obj = f ? f->obj : 0;
    DosExitCritSec();
    if( !f ) return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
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
    return( old( hwnd, msg, mp1, mp2 ) );
}

void wrp_wps_view_frame( WPObject *obj, HWND frame )
{
    WrpViewFrame *f = (WrpViewFrame *)SOMMalloc( sizeof( *f ) );
    if( !f ) return;
    f->frame = frame;
    f->obj = obj;
    if( !( f->old = WinSubclassWindow( frame, view_frame_proc ) ) ) {
        SOMFree( f );
        return;
    }
    DosEnterCritSec();
    f->next = view_frames;
    view_frames = f;
    DosExitCritSec();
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
    if( found ) WinPostMsg( frame, WM_WRPCLOSEVIEW, 0, 0 );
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
        page_help( p );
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
    return( id );
}

/* ---- The built-in pages ---- */

typedef struct WrpPage {
    WPObject *obj;
    ULONG     kind;
    char      text[3][PAGE_TEXT_MAX];   /* Undo's texts */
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
    control( page, WC_STATIC, label, SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, *y, cx - 2 * MARGIN, LABEL_CY, 0 );
    *y -= ROW_CY;
    e = control( page, WC_ENTRYFIELD, "", ES_MARGIN | ES_AUTOSCROLL, MARGIN, *y, cx - 2 * MARGIN, ROW_CY, id );
    WinSendMsg( e, EM_SETTEXTLIMIT, MPFROMSHORT( limit ), 0 );
    *y -= GROUP_GAP;
}

static void radio( HWND page, LONG *y, LONG cx, PSZ text, ULONG id )
{
    *y -= ROW_CY;
    control( page, WC_BUTTON, text, BS_RADIOBUTTON, 2 * MARGIN, *y, cx - 4 * MARGIN, ROW_CY, id );
}

/* A group box around the rows from `top` down to *y. */
static void group( HWND page, LONG top, LONG *y, LONG cx, PSZ title )
{
    *y -= MARGIN / 2;
    control( page, WC_STATIC, title, SS_GROUPBOX, MARGIN / 2, *y, cx - MARGIN, top - *y, 0 );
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

static void fill_sort( HWND page, WPFolder *folder )
{
    ULONG index;
    BOOL  always;
    wrp_wps_folder_sort( folder, &index, &always );
    WinSendDlgItemMsg( page, ID_SORT_LIST, LM_SELECTITEM, MPFROMSHORT( index ), MPFROMSHORT( TRUE ) );
    check( page, ID_SORT_ALWAYS, always );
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
        if( type == EAT_MVMT && len >= 6 ) at = 6, memcpy( &type, v + 6, 2 );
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

/* A file date and time as "YYYY-MM-DD HH:MM:SS" (TODO(unverified): the
 * country's format is not followed). */
static void date_text( char *out, size_t cap, PSZ label, FDATE d, FTIME t )
{
    snprintf( out, cap, "%s %04u-%02u-%02u %02u:%02u:%02u", label, 1980u + d.year, (unsigned)d.month, (unsigned)d.day,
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
        WinSetDlgItemText( page, ID_GEN_TITLE, p->text[0] );
        y -= LABEL_CY;
        control( page, WC_STATIC, "Icon:", SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        /* Below the icon (drawn in WM_PAINT). */
        y -= GROUP_GAP + ICON_CX + GROUP_GAP + ROW_CY;
        control( page, WC_BUTTON, "Template", BS_CHECKBOX, MARGIN, y, cx - 2 * MARGIN, ROW_CY, ID_GEN_TEMPLATE );
        p->value[0] = ( _wpQueryStyle( obj ) & OBJSTYLE_TEMPLATE ) != 0;
        check( page, ID_GEN_TEMPLATE, p->value[0] );
        /* An object a package made through the Workplace Shell names it
         * (ADR-0170 decision 6), so the user knows whose it is. */
        if( ( s = _wpQueryObjectID( obj ) ) != NULL && *s ) {
            char owner[128], line[160];
            if( PrfQueryProfileString( HINI_USERPROFILE, OWNERS_APP, s, "", owner, sizeof( owner ) ) && owner[0] ) {
                snprintf( line, sizeof( line ), "Made by package %s", owner );
                y -= GROUP_GAP;
                text_line( page, &y, cx, line, ID_GEN_PACKAGE );
            }
        }
        break;
    case WRP_PAGE_FILE1: {
        char path[CCHMAXPATH];
        y -= LABEL_CY;
        control( page, WC_STATIC, "Physical name:", SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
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
        char  line[64];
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
        snprintf( line, sizeof( line ), "File size: %lu bytes", (unsigned long)_wpQueryFileSize( f ) );
        text_line( page, &y, cx, line, ID_FILE_SIZE );
        snprintf( line, sizeof( line ), "Extended attributes: %lu bytes", (unsigned long)_wpQueryEASize( f ) );
        text_line( page, &y, cx, line, ID_FILE_EASIZE );
        break;
    }
    case WRP_PAGE_DISK: {
        ULONG      drive = _wpQueryLogicalDrive( (WPDisk *)obj );
        char       line[96], device[3] = { (char)( 'A' + drive - 1 ), ':', '\0' };
        BYTE       buf[300];
        ULONG      cb = sizeof( buf );
        FSALLOCATE a;
        snprintf( line, sizeof( line ), "Drive: %s", device );
        text_line( page, &y, cx, line, ID_DISK_DRIVE );
        /* FSQBUFFER2: iType, cbName, cbFSDName, cbFSAData (USHORTs), then
         * the device name and the file system's, each with its NUL. */
        strcpy( line, "File system: " );
        if( DosQueryFSAttach( device, 0, FSAIL_QUERYNAME, buf, &cb ) == NO_ERROR && cb > 8 ) {
            USHORT name = *(PUSHORT)( buf + 2 ), fsd = *(PUSHORT)( buf + 4 );
            if( 8UL + name + 1 + fsd < cb ) strncat( line, (char *)buf + 8 + name + 1, sizeof( line ) - strlen( line ) - 1 );
        }
        text_line( page, &y, cx, line, ID_DISK_FS );
        /* FSIL_VOLSER: the serial number (ULONG), then the label's length
         * (BYTE) and the label. */
        strcpy( line, "Label: " );
        memset( buf, 0, sizeof( buf ) );
        if( DosQueryFSInfo( drive, FSIL_VOLSER, buf, 64 ) == NO_ERROR && buf[4] <= 11 )
            strncat( line, (char *)buf + 5, buf[4] );
        text_line( page, &y, cx, line, ID_DISK_LABEL );
        y -= GROUP_GAP;
        if( DosQueryFSInfo( drive, FSIL_ALLOC, &a, sizeof( a ) ) == NO_ERROR ) {
            snprintf( line, sizeof( line ), "Total size: %llu KB", kilobytes( a.cUnit, a.cSectorUnit, a.cbSector ) );
            text_line( page, &y, cx, line, ID_DISK_TOTAL );
            snprintf( line, sizeof( line ), "Free space: %llu KB", kilobytes( a.cUnitAvail, a.cSectorUnit, a.cbSector ) );
            text_line( page, &y, cx, line, ID_DISK_FREE );
        }
        break;
    }
    case WRP_PAGE_PACKAGE: {
        /* A package's identity and its signer (ADR-0165): read only. */
        WRPPACKAGEINFO info;
        char line[320], signer[WRP_FINGERPRINT_SIZE];
        BOOL known = file_path( obj, line ) && WrpQueryPackageInfo( (PCSZ)line, &info ) == NO_ERROR;
        APIRET rc = known ? WrpQueryPackageSigner( (PCSZ)line, signer, sizeof( signer ) ) : ERROR_BAD_FORMAT;
        snprintf( line, sizeof( line ), "ID: %s", known ? info.szId : "" );
        text_line( page, &y, cx, line, ID_PKG_ID );
        snprintf( line, sizeof( line ), "Version: %s", known ? info.szVersion : "" );
        text_line( page, &y, cx, line, ID_PKG_VERSION );
        snprintf( line, sizeof( line ), "Program: %s", known ? info.szProgram : "" );
        text_line( page, &y, cx, line, ID_PKG_PROGRAM );
        y -= GROUP_GAP;
        if( rc != NO_ERROR ) strcpy( line, "Signed by: the signature does not hold" );
        else if( !signer[0] ) strcpy( line, "Signed by: nobody (not signed)" );
        else snprintf( line, sizeof( line ), "Signed by: %s", signer );
        text_line( page, &y, cx, line, ID_PKG_SIGNER );
        break;
    }
    case WRP_PAGE_FILE3:
        entry( page, &y, cx, "Comments:", ID_FILE_COMMENTS, PAGE_TEXT_MAX - 1 );
        ea_text( obj, ".COMMENTS", p->text[0], PAGE_TEXT_MAX );
        WinSetDlgItemText( page, ID_FILE_COMMENTS, p->text[0] );
        y -= GROUP_GAP;
        top = y;
        y -= ROW_CY;
        control( page, WC_BUTTON, "Archived", BS_CHECKBOX, 2 * MARGIN, y, cx - 4 * MARGIN, ROW_CY, ID_FILE_ARCHIVED );
        y -= ROW_CY;
        control( page, WC_BUTTON, "Read only", BS_CHECKBOX, 2 * MARGIN, y, cx - 4 * MARGIN, ROW_CY, ID_FILE_READONLY );
        y -= ROW_CY;
        control( page, WC_BUTTON, "Hidden", BS_CHECKBOX, 2 * MARGIN, y, cx - 4 * MARGIN, ROW_CY, ID_FILE_HIDDEN );
        y -= ROW_CY;
        control( page, WC_BUTTON, "System", BS_CHECKBOX, 2 * MARGIN, y, cx - 4 * MARGIN, ROW_CY, ID_FILE_SYSTEM );
        group( page, top, &y, cx, "Flags" );
        p->value[0] = _wpQueryAttr( (WPFileSystem *)obj );
        attr_checks( page, obj );
        break;
    case WRP_PAGE_WINDOW:
        top = y;
        radio( page, &y, cx, "Hide button", ID_WIN_HIDEBTN );
        radio( page, &y, cx, "Minimize button", ID_WIN_MINBTN );
        group( page, top, &y, cx, "Button appearance" );
        top = y;
        radio( page, &y, cx, "Hide window", ID_WIN_MINHIDE );
        radio( page, &y, cx, "Minimize window to viewer", ID_WIN_MINVIEWER );
        radio( page, &y, cx, "Minimize window to desktop", ID_WIN_MINDESKTOP );
        group( page, top, &y, cx, "Minimize button behavior" );
        top = y;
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
        if( pd ) {
            strncpy( p->text[0], pd->pszExecutable ? pd->pszExecutable : "", PAGE_TEXT_MAX - 1 );
            strncpy( p->text[1], pd->pszParameters ? pd->pszParameters : "", PAGE_TEXT_MAX - 1 );
            strncpy( p->text[2], pd->pszStartupDir ? pd->pszStartupDir : "", PAGE_TEXT_MAX - 1 );
            SOMFree( pd );
        }
        WinSetDlgItemText( page, ID_PGM_EXE, p->text[0] );
        WinSetDlgItemText( page, ID_PGM_PARAMS, p->text[1] );
        WinSetDlgItemText( page, ID_PGM_DIR, p->text[2] );
        break;
    }
    case WRP_PAGE_SORT: {
        PSZ   titles[WRP_WPS_SORT_FIELDS_MAX];
        ULONG n = wrp_wps_sort_fields( titles, NULL, WRP_WPS_SORT_FIELDS_MAX ), i;
        BOOL  always;
        y -= LABEL_CY;
        control( page, WC_STATIC, "Sort by:", SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN, y, cx - 2 * MARGIN, LABEL_CY, 0 );
        top = y;
        y -= ROW_CY * 5;
        control( page, WC_LISTBOX, "", 0, MARGIN, y, cx - 2 * MARGIN, top - y, ID_SORT_LIST );
        for( i = 0; i < n; i++ ) {
            WinSendDlgItemMsg( page, ID_SORT_LIST, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( titles[i] ) );
        }
        y -= GROUP_GAP + ROW_CY;
        control( page, WC_BUTTON, "Always maintain sort order", BS_CHECKBOX, MARGIN, y, cx - 2 * MARGIN, ROW_CY,
                 ID_SORT_ALWAYS );
        wrp_wps_folder_sort( (WPFolder *)obj, &p->value[0], &always );
        p->value[1] = always;
        fill_sort( page, (WPFolder *)obj );
        break;
    }
    }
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
        WinSetDlgItemText( page, ID_GEN_TITLE, _wpQueryTitle( obj ) );
        _wpSetStyle( obj, undo && p->value[0] ? style | OBJSTYLE_TEMPLATE : style );
        check( page, ID_GEN_TEMPLATE, undo && p->value[0] );
        break;
    }
    case WRP_PAGE_FILE1:
        set_ea_text( obj, ".SUBJECT", undo ? p->text[0] : "", FALSE );
        WinSetDlgItemText( page, ID_FILE_SUBJECT, undo ? p->text[0] : "" );
        break;
    case WRP_PAGE_FILE2:
        break;
    case WRP_PAGE_FILE3:
        /* Default clears the comments; the flags stay as they are. */
        set_ea_text( obj, ".COMMENTS", undo ? p->text[0] : "", TRUE );
        WinSetDlgItemText( page, ID_FILE_COMMENTS, undo ? p->text[0] : "" );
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
        /* Default: no parameters and no working directory; the program
         * stays. */
        if( undo ) set_prog( (WPProgram *)obj, ID_PGM_EXE, p->text[0] );
        set_prog( (WPProgram *)obj, ID_PGM_PARAMS, undo ? p->text[1] : "" );
        set_prog( (WPProgram *)obj, ID_PGM_DIR, undo ? p->text[2] : "" );
        if( undo ) WinSetDlgItemText( page, ID_PGM_EXE, p->text[0] );
        WinSetDlgItemText( page, ID_PGM_PARAMS, undo ? p->text[1] : "" );
        WinSetDlgItemText( page, ID_PGM_DIR, undo ? p->text[2] : "" );
        break;
    case WRP_PAGE_SORT:
        wrp_wps_set_folder_sort( (WPFolder *)obj, undo ? p->value[0] : 0, undo ? (BOOL)p->value[1] : FALSE );
        fill_sort( page, (WPFolder *)obj );
        break;
    }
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
        if( id != ID_GEN_TITLE || code != EN_CHANGE ) return;
        WinQueryDlgItemText( page, ID_GEN_TITLE, sizeof( text ), text );
        if( text[0] && strcmp( text, _wpQueryTitle( obj ) ? _wpQueryTitle( obj ) : "" ) ) _wpSetTitle( obj, text );
        break;
    case WRP_PAGE_FILE1:
    case WRP_PAGE_FILE3:
        /* The subject and comments as they are typed; the flags as they
         * are clicked. */
        if( ( id == ID_FILE_SUBJECT || id == ID_FILE_COMMENTS ) && code == EN_CHANGE ) {
            WinQueryDlgItemText( page, id, sizeof( text ), text );
            set_ea_text( obj, id == ID_FILE_SUBJECT ? ".SUBJECT" : ".COMMENTS", text, id == ID_FILE_COMMENTS );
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
        if( code != EN_CHANGE || id < ID_PGM_EXE || id > ID_PGM_DIR ) return;
        WinQueryDlgItemText( page, id, sizeof( text ), text );
        set_prog( (WPProgram *)obj, id, text );
        break;
    case WRP_PAGE_SORT: {
        ULONG index;
        BOOL  always;
        wrp_wps_folder_sort( (WPFolder *)obj, &index, &always );
        if( id == ID_SORT_LIST && code == LN_SELECT ) {
            LONG sel = LONGFROMMR( WinSendDlgItemMsg( page, ID_SORT_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            if( sel < 0 || (ULONG)sel == index ) return;
            wrp_wps_set_folder_sort( (WPFolder *)obj, (ULONG)sel, always );
        } else if( id == ID_SORT_ALWAYS && code == BN_CLICKED ) {
            wrp_wps_set_folder_sort( (WPFolder *)obj, index, !always );
            check( page, ID_SORT_ALWAYS, !always );
        }
        break;
    }
    }
}

static MRESULT EXPENTRY page_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WrpPage *p = (WrpPage *)WinQueryWindowPtr( hwnd, QW_PAGE_DATA );
    switch( msg ) {
    case WM_CONTROL:
        if( p ) page_control( hwnd, p, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ) );
        return( 0 );
    case WM_COMMAND:
        if( p && ( SHORT1FROMMP( mp1 ) == WPSETTINGS_UNDO || SHORT1FROMMP( mp1 ) == WPSETTINGS_DEFAULT ) ) {
            reset_page( hwnd, p, SHORT1FROMMP( mp1 ) == WPSETTINGS_UNDO );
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
    /* File's pages 2 and 3 go under its tab. */
    pi.usPageStyleFlags = ( kind == WRP_PAGE_FILE2 || kind == WRP_PAGE_FILE3 ? BKA_MINOR : BKA_MAJOR ) | BKA_AUTOPAGESIZE;
    pi.usPageInsertFlags = BKA_FIRST;
    pi.pszName = kinds[kind].name;
    pi.idDefaultHelpPanel = (USHORT)kinds[kind].help;
    pi.pszHelpLibraryName = WRP_WPS_HELP_LIBRARY;
    if( !( id = _wpInsertSettingsPage( obj, nb, &pi ) ) ) WinDestroyWindow( page );
    return( id );
}

/* ---- The view ---- */

static MRESULT EXPENTRY view_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPObject *obj = (WPObject *)WinQueryWindowPtr( hwnd, QW_VIEW_OBJ );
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
    if( _wpQueryStyle( obj ) & OBJSTYLE_NOSETTINGS ) return( NULLHANDLE );
    fl |= wrp_wps_view_buttons( obj );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), VIEW_CLASS, view_proc, CS_SIZEREDRAW, VIEW_WORDS );
    if( !( frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, VIEW_CLASS, "", 0, NULLHANDLE, 0, &client ) ) ) {
        return( NULLHANDLE );
    }
    WinSetWindowPtr( client, QW_VIEW_OBJ, obj );
    nb = WinCreateWindow( client, WC_NOTEBOOK, "", WS_VISIBLE | BKS_TABBEDDIALOG, 0, 0, MEASURE_CX, MEASURE_CY, client,
                          HWND_TOP, WRP_SETTINGS_NOTEBOOK, NULL, NULL );
    u = (PUSEITEM)_wpAllocMem( obj, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
    if( !nb || !u ) {
        if( u ) _wpFreeMem( obj, (PBYTE)u );
        WinDestroyWindow( frame );
        return( NULLHANDLE );
    }
    WinSendMsg( nb, BKM_SETNOTEBOOKBUTTONS, MPFROMLONG( 3 ), MPFROMP( buttons ) );
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = OPEN_SETTINGS;
    v->handle = frame;
    _wpAddToObjUseList( obj, u );
    _wpRegisterView( obj, frame, VIEW_TITLE );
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
