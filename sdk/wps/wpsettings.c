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
 * - The built-in pages (General, Window, Program, Sort) are windows of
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
#include <stdlib.h>
#include <string.h>
#include <wpobject.h>
#include <wpfsys.h>
#include <wpfolder.h>
#include <wpabstract.h>
#include <wppgm.h>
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
    WrpViewFrame **link = &view_frames, *f;
    PFNWP          old;
    while( *link && ( *link )->frame != hwnd ) link = &( *link )->next;
    if( !( f = *link ) ) return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
    old = f->old;
    if( msg == WM_SYSCOMMAND && SHORT1FROMMP( mp1 ) == SC_MINIMIZE && _wpQueryMinWindow( f->obj ) == MINWIN_HIDDEN ) {
        mp1 = MPFROMSHORT( SC_HIDE );
    } else if( msg == WM_DESTROY ) {
        *link = f->next;
        SOMFree( f );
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
    f->next = view_frames;
    view_frames = f;
}

/* ---- Pages: Help ---- */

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
    WrpPageHelp **link = &page_helps, *p;
    PFNWP         old;
    while( *link && ( *link )->page != hwnd ) link = &( *link )->next;
    if( !( p = *link ) ) return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
    old = p->old;
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == WPSETTINGS_HELP ) {
        page_help( p );
        return( 0 );
    }
    if( msg == WM_DESTROY ) {
        *link = p->next;
        SOMFree( p );
    }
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
    p->next = page_helps;
    page_helps = p;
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
    if( !( id = (ULONG)WinSendMsg( nb, BKM_INSERTPAGE, MPFROMLONG( near ), MPFROM2SHORT( style, how ) ) ) ) return( 0 );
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
        if( title && title[0] ) _wpSetTitle( obj, title );
        WinSetDlgItemText( page, ID_GEN_TITLE, _wpQueryTitle( obj ) );
        break;
    }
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
        /* The title as it is typed; an empty one is not taken. */
        if( id != ID_GEN_TITLE || code != EN_CHANGE ) return;
        WinQueryDlgItemText( page, ID_GEN_TITLE, sizeof( text ), text );
        if( text[0] && strcmp( text, _wpQueryTitle( obj ) ? _wpQueryTitle( obj ) : "" ) ) _wpSetTitle( obj, text );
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
            LONG sel = (LONG)WinSendDlgItemMsg( page, ID_SORT_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 );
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
    WrpPage *p = (WrpPage *)WinQueryWindowULong( hwnd, QW_PAGE_DATA );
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
    WinSetWindowULong( page, QW_PAGE_DATA, (ULONG)p );
    build_page( page, p, cx, cy );
    memset( &pi, 0, sizeof( pi ) );
    pi.cb = sizeof( pi );
    pi.hwndPage = page;
    pi.usPageStyleFlags = BKA_MAJOR | BKA_AUTOPAGESIZE;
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
    WPObject *obj = (WPObject *)WinQueryWindowULong( hwnd, QW_VIEW_OBJ );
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
    WinSetWindowULong( client, QW_VIEW_OBJ, (ULONG)obj );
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
