/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * taskbar.c - the Workplace Shell's Task Bar (ADR-0192): a bar across the
 * top of the screen, kept above every other frame (WrpSetTaskbarWindow;
 * maximized frames stay below it, the session's work area). Left to right:
 *
 * - **Warpine**: a menu of the Productivity folder's objects, the Drives
 *   folder, the Trash Bin, the LaunchPad, the Color and Wallpaper Palettes
 *   (palette.c, ADR-0208) and Shut down;
 * - **Window List**: the session's programs, one to switch to; Ctrl+Esc in
 *   any program (or a system menu's Window list) opens the Window List
 *   window instead: the programs in a list, to show, hide or close one, or
 *   to tile or cascade them all (round eight P6);
 * - a button for each program in the switch list (the active one shown
 *   pressed): a click switches to it, or minimizes it when it is active;
 *   button 2 offers Restore, Minimize and Close;
 * - a place for the input method's mode (ADR-0215), which the desktop draws
 *   there while there is one;
 * - the clock.
 *
 * It reads the switch list again when the session's list changes
 * (WM_WRPSWITCHCHANGED) and once a minute with the clock. The look and
 * the layout are Warpine's own (unverified).
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOSPROCESS
#define INCL_DOSDATETIME
#define INCL_WINWORKPLACE
#define INCL_WINSWITCHLIST
#include <os2.h>
#include <os2/warpine.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wpobject.h>
#include <wpfolder.h>
#include "taskbar.h"
#include "palette.h"
#include "../common/texts.h"

/* WPSCLS.DLL (wpdesk.c): an object's title as the views show it. */
extern PSZ wrp_wps_shown_title( WPObject *obj );

#define BAR_CLASS     "WrpTaskBar"
#define BAR_CY        28
#define MENU_CX       96
#define LIST_CX       104
#define CLOCK_CX      64
#define MODE_CX       44
#define BUTTON_MAX_CX 180
#define GAP           4
#define BUTTONS_X     ( GAP + MENU_CX + GAP + LIST_CX + GAP )  /* the first program button */
#define MAX_ENTRIES   64
#define TID_CLOCK     1
#define CLOCK_MS      30000
/* Menu ids: the Warpine menu's objects from MID_OBJECT, the Window List's
 * entries from MID_ENTRY, a button's commands. */
#define MID_OBJECT    0x6000
#define MID_SHUTDOWN  0x6100
#define MID_COLORS    0x6101
#define MID_WALLPAPERS 0x6102
#define MID_ENTRY     0x6200
#define MID_RESTORE   0x6300
#define MID_MINIMIZE  0x6301
#define MID_CLOSE     0x6302
#define MAX_OBJECTS   64
/* The Warpine button's own typeface (the user's choice, 2026-12-12):
 * IBM Plex Serif Bold Italic, one of Warpine's embedded faces. */
#define BRAND_FACE    "IBM Plex Serif Bold Italic"
#define BRAND_PX      16
#define LCID_BRAND    1L
/* The button's picture (ADR-0192 addendum 2026-12-13): the Warpine logo,
 * 76 x 20, cut by assets/src/brand.sh into WPSHELL.EXE's resources
 * (wpshell.rc), with a mask for its transparent blit. The text in
 * BRAND_FACE is only the fallback when they cannot be loaded. The ids
 * are taskbar.h's. */
/* Cascaded frames: three quarters of the work area each, one title bar
 * apart (Warpine's own choice). */
#define CASCADE_SHARE( x ) ( ( x ) * 3 / 4 )

static HWND     bar_frame, bar_client;
static SWENTRY  entries[MAX_ENTRIES];
static ULONG    n_entries;
static HOBJECT  menu_objects[MAX_OBJECTS];
static ULONG    n_menu_objects;
/* What an open menu is for, kept when it opens: the entries are read
 * again while it is open (WM_WRPSWITCHCHANGED, the clock), and must not
 * turn a choice into another program's (code review 2026-12-12). */
static HWND     picked_frame;              /* a button-2 menu's program */
static HSWITCH  listed[MAX_ENTRIES];       /* the Window List's entries */
static ULONG    n_listed;

/* The programs to show: the switch list's visible entries with a window,
 * but this process's own. */
static void read_entries( void )
{
    HAB      hab = WinQueryAnchorBlock( bar_client );
    PSWBLOCK sw;
    ULONG    n, size, i;
    PID      me;
    TID      tid;
    n_entries = 0;
    WinQueryWindowProcess( bar_frame, &me, &tid );
    n = WinQuerySwitchList( hab, NULL, 0 );
    size = sizeof( SWBLOCK ) + n * sizeof( SWENTRY );
    if( !n || !( sw = (PSWBLOCK)malloc( size ) ) ) return;
    n = WinQuerySwitchList( hab, sw, size );
    for( i = 0; i < n && n_entries < MAX_ENTRIES; i++ ) {
        SWCNTRL *c = &sw->aswentry[i].swctl;
        if( !c->hwnd || c->idProcess == me || c->uchVisibility == SWL_INVISIBLE ) continue;
        entries[n_entries++] = sw->aswentry[i];
    }
    free( sw );
}

/* The program buttons' width, sharing what is left after the fixed parts. */
static LONG button_cx( LONG width )
{
    LONG room = width - MENU_CX - LIST_CX - CLOCK_CX - MODE_CX - 5 * GAP;
    LONG cx = n_entries ? room / (LONG)n_entries : BUTTON_MAX_CX;
    return( cx > BUTTON_MAX_CX ? BUTTON_MAX_CX : cx < 24 ? 24 : cx );
}

/* Program button `i` of a bar client `width` by `height` pels. */
static void button_rect( ULONG i, LONG width, LONG height, RECTL *r )
{
    LONG cx = button_cx( width );
    r->xLeft = BUTTONS_X + (LONG)i * cx;
    r->xRight = r->xLeft + cx - 2;
    r->yBottom = 2;
    r->yTop = height - 2;
}

/* Tell Warpine where the program buttons are, so that a window minimized
 * shrinks into its own (ADR-0216): what changed since the last time, and
 * the frames that have none any more. */
static void place_buttons( HWND hwnd )
{
    static HWND  placed[MAX_ENTRIES + 1];
    static RECTL places[MAX_ENTRIES + 1];
    static ULONG n_placed;
    HWND  frames[MAX_ENTRIES + 1];
    RECTL rects[MAX_ENTRIES + 1], r;
    ULONG i, j, n = 0;
    WinQueryWindowRect( hwnd, &r );
    for( i = 0; i < n_entries; i++ ) {
        frames[n] = entries[i].swctl.hwnd;
        button_rect( i, r.xRight, r.yTop, &rects[n] );
        WinMapWindowPoints( hwnd, bar_frame, (PPOINTL)&rects[n], 2 );
        for( j = 0; j < n && frames[j] != frames[n]; j++ );
        if( j == n ) n++;               /* a frame's first button counts */
    }
    /* The bar's own is the place for the input method's mode. */
    frames[n] = bar_frame;
    rects[n].xRight = r.xRight - GAP - CLOCK_CX;
    rects[n].xLeft = rects[n].xRight - MODE_CX;
    rects[n].yBottom = 2;
    rects[n].yTop = r.yTop - 2;
    WinMapWindowPoints( hwnd, bar_frame, (PPOINTL)&rects[n], 2 );
    n++;
    for( i = 0; i < n_placed; i++ ) {
        for( j = 0; j < n && frames[j] != placed[i]; j++ );
        if( j == n ) WrpSetTaskbarButtonRect( placed[i], NULL );
    }
    for( i = 0; i < n; i++ ) {
        for( j = 0; j < n_placed && placed[j] != frames[i]; j++ );
        if( j == n_placed || memcmp( &places[j], &rects[i], sizeof( RECTL ) ) )
            WrpSetTaskbarButtonRect( frames[i], &rects[i] );
    }
    memcpy( placed, frames, n * sizeof( HWND ) );
    memcpy( places, rects, n * sizeof( RECTL ) );
    n_placed = n;
}

/* A raised (or pressed) button face with its text. */
static void draw_button( HPS hps, RECTL *r, const char *text, BOOL pressed );

/* The Warpine button's text in the brand face, the PS's font then
 * restored: the fallback for a missing picture. */
static void draw_brand_text( HPS hps, RECTL *r )
{
    FATTRS fat;
    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength  = sizeof( fat );
    fat.lMaxBaselineExt = BRAND_PX;
    strcpy( fat.szFacename, BRAND_FACE );
    if( GpiCreateLogFont( hps, NULL, LCID_BRAND, &fat ) != GPI_ERROR ) {
        GpiSetCharSet( hps, LCID_BRAND );
        draw_button( hps, r, "Warpine", FALSE );
        GpiSetCharSet( hps, LCID_DEFAULT );
        GpiDeleteSetId( hps, LCID_BRAND );
    } else {
        draw_button( hps, r, "Warpine", FALSE );
    }
}

/* The Warpine button: its face, then the logo centred on it, the mask
 * ANDed in and the picture ORed over it, so the face's colour shows
 * around the logo whatever the scheme. The bitmaps are loaded at the
 * first paint and kept. */
static void draw_brand_button( HPS hps, RECTL *r )
{
    static HBITMAP   picture, mask;
    static BOOL      tried;
    BITMAPINFOHEADER2 info;
    POINTL           aptl[4];
    LONG             cx, cy;
    if( !tried ) {
        tried = TRUE;
        picture = GpiLoadBitmap( hps, NULLHANDLE, ID_BRAND, 0, 0 );
        mask = GpiLoadBitmap( hps, NULLHANDLE, ID_BRAND_MASK, 0, 0 );
        /* Both or neither: one alone is no use, so it goes (code review
         * 2026-12-14). */
        if( !picture || !mask ) {
            if( picture ) GpiDeleteBitmap( picture );
            if( mask ) GpiDeleteBitmap( mask );
            picture = mask = NULLHANDLE;
        }
    }
    memset( &info, 0, sizeof( info ) );
    info.cbFix = sizeof( info );
    if( !picture || !mask || !GpiQueryBitmapInfoHeader( picture, &info ) ) {
        draw_brand_text( hps, r );
        return;
    }
    draw_button( hps, r, "", FALSE );
    cx = (LONG)info.cx;
    cy = (LONG)info.cy;
    aptl[0].x = r->xLeft + ( r->xRight - r->xLeft - cx ) / 2;
    aptl[0].y = r->yBottom + ( r->yTop - r->yBottom - cy ) / 2;
    aptl[1].x = aptl[0].x + cx - 1;   /* GpiWCBitBlt: target inclusive, */
    aptl[1].y = aptl[0].y + cy - 1;
    aptl[2].x = 0;                    /* source exclusive */
    aptl[2].y = 0;
    aptl[3].x = cx;
    aptl[3].y = cy;
    GpiWCBitBlt( hps, mask, 4, aptl, ROP_SRCAND, BBO_IGNORE );
    GpiWCBitBlt( hps, picture, 4, aptl, ROP_SRCPAINT, BBO_IGNORE );
}

static void draw_button( HPS hps, RECTL *r, const char *text, BOOL pressed )
{
    RECTL inner = *r;
    WinFillRect( hps, r, SYSCLR_BUTTONMIDDLE );
    WinDrawBorder( hps, r, 1, 1, pressed ? SYSCLR_BUTTONDARK : SYSCLR_BUTTONLIGHT,
                   pressed ? SYSCLR_BUTTONLIGHT : SYSCLR_BUTTONDARK, DB_PATCOPY );
    inner.xLeft += 6;
    inner.xRight -= 4;
    WinDrawText( hps, -1, (PCH)text, &inner, SYSCLR_MENUTEXT, 0, DT_LEFT | DT_VCENTER );
}

static void paint( HWND hwnd )
{
    RECTL r, b;
    HPS   hps;
    ULONG i;
    HWND  active = WinQueryActiveWindow( HWND_DESKTOP );
    DATETIME dt;
    char  clock[8];
    place_buttons( hwnd );
    hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
    WinQueryWindowRect( hwnd, &r );
    WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
    b.yBottom = 2;
    b.yTop = r.yTop - 2;
    b.xLeft = GAP;
    b.xRight = b.xLeft + MENU_CX;
    draw_brand_button( hps, &b );
    b.xLeft = b.xRight + GAP;
    b.xRight = b.xLeft + LIST_CX;
    draw_button( hps, &b, T( WINDOW_LIST ), FALSE );
    for( i = 0; i < n_entries; i++ ) {
        button_rect( i, r.xRight, r.yTop, &b );
        draw_button( hps, &b, entries[i].swctl.szSwtitle, entries[i].swctl.hwnd == active );
    }
    DosGetDateTime( &dt );
    snprintf( clock, sizeof( clock ), "%02u:%02u", (unsigned)dt.hours, (unsigned)dt.minutes );
    b.xRight = r.xRight - GAP;
    b.xLeft = b.xRight - CLOCK_CX;
    WinDrawText( hps, -1, (PCH)clock, &b, SYSCLR_WINDOWTEXT, 0, DT_CENTER | DT_VCENTER );
    WinEndPaint( hps );
}

/* Show `menu` hanging below the bar from x (round five S2, ADR-0192
 * addendum): its height read from its window (a pop-up menu formats
 * itself as items go in), its top on the bar's bottom edge. */
static void popup_below( HWND hwnd, HWND menu, LONG x )
{
    /* Closed, a pop-up menu is only hidden: the one before goes now. */
    static HWND shown;
    SWP         swp;
    LONG y = 0;
    if( WinQueryWindowPos( menu, &swp ) && swp.cy > 0 ) y = -swp.cy;
    if( shown && WinIsWindow( WinQueryAnchorBlock( hwnd ), shown ) ) WinDestroyWindow( shown );
    shown = menu;
    WinPopupMenu( hwnd, hwnd, menu, x, y, 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
}

static void add_item( HWND menu, ULONG id, const char *text )
{
    MENUITEM mi;
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = (USHORT)id;
    WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( text ) );
}

/* An object of the Warpine menu, with its title as the item's text. */
static void add_object( HWND menu, WPObject *obj )
{
    if( !obj || n_menu_objects >= MAX_OBJECTS ) return;
    menu_objects[n_menu_objects] = _wpQueryHandle( obj );
    add_item( menu, MID_OBJECT + n_menu_objects, wrp_wps_shown_title( obj ) );
    n_menu_objects++;
}

/* The Warpine menu: Productivity's objects, then the system's places. */
static void warpine_menu( HWND hwnd )
{
    HWND      menu = WinCreateMenu( HWND_DESKTOP, NULL );
    WPFolder *tools;
    WPObject *o;
    const char *places[] = { "<WP_DRIVES>", "<WP_TRASH>", "<WP_LAUNCHPAD>" };
    ULONG     i;
    if( !menu ) return;
    /* Taken after the menu, so a failure leaves no lock behind. */
    tools = _wpclsQueryFolder( _WPObject, "<WP_TOOLS>", TRUE );
    n_menu_objects = 0;
    if( tools ) {
        _wpPopulate( tools, 0, NULL, FALSE );
        /* Room kept for the system's places below. */
        for( o = _wpQueryContent( tools, NULL, QC_FIRST ); o && n_menu_objects < MAX_OBJECTS - 3;
             o = _wpQueryContent( tools, o, QC_NEXT ) )
            add_object( menu, o );
        _wpUnlockObject( (WPObject *)tools );
    }
    {
        MENUITEM mi;
        memset( &mi, 0, sizeof( mi ) );
        mi.iPosition = MIT_END;
        mi.afStyle = MIS_SEPARATOR;
        WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), 0 );
    }
    for( i = 0; i < sizeof( places ) / sizeof( places[0] ); i++ ) {
        WPObject *p = _wpclsQueryObject( _WPObject, WinQueryObject( (PSZ)places[i] ) );
        if( p ) { add_object( menu, p ); _wpUnlockObject( p ); }
    }
    add_item( menu, MID_COLORS, T( COLOR_PALETTE_ITEM ) );
    add_item( menu, MID_WALLPAPERS, T( WALLPAPER_PALETTE_ITEM ) );
    add_item( menu, MID_SHUTDOWN, T( SHUT_DOWN ) );
    popup_below( hwnd, menu, GAP );
}

/* The Window List button's menu of the programs. */
static void window_list( HWND hwnd )
{
    HWND  menu = WinCreateMenu( HWND_DESKTOP, NULL );
    ULONG i;
    if( !menu ) return;
    read_entries();
    for( i = 0; i < n_entries; i++ ) {
        listed[i] = entries[i].hswitch;
        add_item( menu, MID_ENTRY + i, entries[i].swctl.szSwtitle );
    }
    n_listed = n_entries;
    popup_below( hwnd, menu, GAP + MENU_CX + GAP );
}

/* The Window List window (round eight P6): open while wl_dialog is, its
 * list box showing wl_frames' programs, kept when it is filled, so that a
 * change of the switch list meanwhile never turns a choice into another
 * program's. */
static HWND     wl_dialog;
static HSWITCH  wl_listed[MAX_ENTRIES];
static HWND     wl_frames[MAX_ENTRIES];
static ULONG    wl_n;

/* The list box filled from the switch list, the program selected before
 * selected again (else the first). */
static void wl_fill( HWND dlg )
{
    HWND    lb = WinWindowFromID( dlg, IDD_WL_LIST );
    LONG    s = LONGFROMMR( WinSendMsg( lb, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    HSWITCH was = ( s >= 0 && (ULONG)s < wl_n ) ? wl_listed[s] : NULLHANDLE;
    ULONG   i, pick = 0;
    read_entries();
    WinSendMsg( lb, LM_DELETEALL, 0, 0 );
    for( i = 0; i < n_entries; i++ ) {
        wl_listed[i] = entries[i].hswitch;
        wl_frames[i] = entries[i].swctl.hwnd;
        if( wl_listed[i] == was ) pick = i;
        WinSendMsg( lb, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( entries[i].swctl.szSwtitle ) );
    }
    wl_n = n_entries;
    if( wl_n ) WinSendMsg( lb, LM_SELECTITEM, MPFROMSHORT( pick ), MPFROMSHORT( TRUE ) );
}

/* The work area the frames are arranged in: the screen below the bar. */
static void work_area( LONG *cx, LONG *cy )
{
    *cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN );
    *cy = WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) - BAR_CY;
}

/* The listed frames Tile and Cascade arrange: those still there, shown
 * and not minimized (a hidden or minimized program stays so; code review
 * 2026-12-16), into `out`; how many. */
static ULONG arranged( HWND *out )
{
    HAB   hab = WinQueryAnchorBlock( bar_client );
    ULONG i, n = 0;
    SWP   swp;
    for( i = 0; i < wl_n; i++ ) {
        HWND f = wl_frames[i];
        if( !WinIsWindow( hab, f ) || !WinIsWindowVisible( f ) ) continue;
        if( WinQueryWindowPos( f, &swp ) && ( swp.fl & SWP_MINIMIZE ) ) continue;
        out[n++] = f;
    }
    return( n );
}

/* A frame restored, then placed at (x, y) sized cx by cy, on top. */
static void place( HWND frame, LONG x, LONG y, LONG cx, LONG cy )
{
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE | SWP_SHOW );
    WinSetWindowPos( frame, HWND_TOP, x, y, cx, cy, SWP_MOVE | SWP_SIZE | SWP_ZORDER | SWP_SHOW );
}

/* Tile: the frames side by side in a grid filling the work area, as many
 * columns as the smallest square takes, the first at the top left. */
static void tile( void )
{
    LONG  wa_cx, wa_cy, cols = 1, rows, i, n;
    HWND  frames[MAX_ENTRIES];
    work_area( &wa_cx, &wa_cy );
    n = (LONG)arranged( frames );
    if( !n ) return;
    while( cols * cols < n ) cols++;
    rows = ( n + cols - 1 ) / cols;
    for( i = 0; i < n; i++ ) {
        LONG cx = wa_cx / cols, cy = wa_cy / rows;
        place( frames[i], ( i % cols ) * cx, wa_cy - ( i / cols + 1 ) * cy, cx, cy );
    }
}

/* Cascade: the frames overlapping from the work area's top left, each a
 * title bar lower and further right, the last listed on top; back at the
 * corner when one would leave the area. */
static void cascade( void )
{
    LONG  wa_cx, wa_cy, cx, cy, step, i, k = 0, n;
    HWND  frames[MAX_ENTRIES];
    work_area( &wa_cx, &wa_cy );
    n = (LONG)arranged( frames );
    cx = CASCADE_SHARE( wa_cx );
    cy = CASCADE_SHARE( wa_cy );
    step = WinQuerySysValue( HWND_DESKTOP, SV_CYTITLEBAR );
    if( step <= 0 ) step = 20;
    for( i = 0; i < n; i++, k++ ) {
        if( k * step + cx > wa_cx || wa_cy - cy - k * step < 0 ) k = 0;
        place( frames[i], k * step, wa_cy - cy - k * step, cx, cy );
    }
}

/* A button of the Window List (or Enter on its list): Show switches to the
 * program selected, Hide and Close act on its frame, Tile and Cascade on
 * all; each but Hide then closes the window (Warpine's own choice), Esc
 * (DID_CANCEL) too. */
static void wl_command( HWND dlg, ULONG id )
{
    LONG s = LONGFROMMR( WinSendDlgItemMsg( dlg, IDD_WL_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    /* The entry's frame still there: a frame gone before the list is
     * refilled is not acted on (code review 2026-12-16). */
    BOOL one = s >= 0 && (ULONG)s < wl_n && WinIsWindow( WinQueryAnchorBlock( dlg ), wl_frames[s] );
    switch( id ) {
    case IDD_WL_SHOW:
        if( !one ) return;
        WinSwitchToProgram( wl_listed[s] );
        break;
    case IDD_WL_HIDE:
        if( one ) WinSetWindowPos( wl_frames[s], NULLHANDLE, 0, 0, 0, 0, SWP_HIDE );
        return;
    case IDD_WL_CLOSE:
        if( !one ) return;
        WinPostMsg( wl_frames[s], WM_CLOSE, 0, 0 );
        break;
    case IDD_WL_TILE:    tile(); break;
    case IDD_WL_CASCADE: cascade(); break;
    case DID_CANCEL:     break;
    default:             return;
    }
    WinDestroyWindow( dlg );
}

static MRESULT EXPENTRY wl_proc( HWND dlg, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG: {
        SWP swp;
        /* Centred on the screen. */
        WinQueryWindowPos( dlg, &swp );
        WinSetWindowPos( dlg, HWND_TOP, ( WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ) - swp.cx ) / 2,
                         ( WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) - swp.cy ) / 2, 0, 0, SWP_MOVE | SWP_ZORDER );
        wl_fill( dlg );
        WinSetFocus( HWND_DESKTOP, WinWindowFromID( dlg, IDD_WL_LIST ) );
        return( (MRESULT)TRUE );
    }
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == IDD_WL_LIST && SHORT2FROMMP( mp1 ) == LN_ENTER ) wl_command( dlg, IDD_WL_SHOW );
        return( 0 );
    case WM_COMMAND:
        wl_command( dlg, SHORT1FROMMP( mp1 ) );
        return( 0 );
    case WM_CLOSE:
        WinDestroyWindow( dlg );
        return( 0 );
    case WM_DESTROY:
        if( wl_dialog == dlg ) wl_dialog = NULLHANDLE;
        break;
    }
    return( WinDefDlgProc( dlg, msg, mp1, mp2 ) );
}

/* The Window List window opened (or, open already, filled again and made
 * active) for Ctrl+Esc. */
static void window_list_window( void )
{
    if( !wl_dialog ) wl_dialog = WinLoadDlg( HWND_DESKTOP, bar_frame, wl_proc, NULLHANDLE, ID_WINLIST, NULL );
    else wl_fill( wl_dialog );
    if( wl_dialog ) WinSetActiveWindow( HWND_DESKTOP, wl_dialog );
}

/* The program button under x, or -1. */
static LONG entry_at( HWND hwnd, LONG x )
{
    RECTL r;
    LONG  left = BUTTONS_X, cx;
    WinQueryWindowRect( hwnd, &r );
    cx = button_cx( r.xRight );
    if( x < left ) return( -1 );
    return( ( x - left ) / cx < (LONG)n_entries ? ( x - left ) / cx : -1 );
}

static void switch_or_minimize( ULONG i )
{
    HWND frame = entries[i].swctl.hwnd;
    if( frame == WinQueryActiveWindow( HWND_DESKTOP ) ) WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_MINIMIZE );
    else WinSwitchToProgram( entries[i].hswitch );
}

/* Shut down, the desktop's own (ADR-0190, WPSCLS.DLL). */
extern void wrp_wps_shut_down( HWND frame );

static MRESULT EXPENTRY bar_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT:
        paint( hwnd );
        return( 0 );
    case WM_WRPWINDOWLIST:
        window_list_window();
        return( 0 );
    case WM_TIMER:
    case WM_WRPSWITCHCHANGED:
        if( msg == WM_WRPSWITCHCHANGED && wl_dialog ) wl_fill( wl_dialog );
        read_entries();
        WinInvalidateRect( hwnd, NULL, FALSE );
        return( 0 );
    case WM_BUTTON1UP: {
        LONG x = SHORT1FROMMP( mp1 ), e;
        if( x < GAP + MENU_CX ) warpine_menu( hwnd );
        else if( x < GAP + MENU_CX + GAP + LIST_CX ) window_list( hwnd );
        else if( ( e = entry_at( hwnd, x ) ) >= 0 ) switch_or_minimize( (ULONG)e );
        return( (MRESULT)TRUE );
    }
    case WM_BUTTON2UP: {
        LONG e = entry_at( hwnd, SHORT1FROMMP( mp1 ) );
        HWND menu;
        if( e < 0 || !( menu = WinCreateMenu( HWND_DESKTOP, NULL ) ) ) return( (MRESULT)TRUE );
        picked_frame = entries[e].swctl.hwnd;
        add_item( menu, MID_RESTORE, T( RESTORE ) );
        add_item( menu, MID_MINIMIZE, T( MINIMIZE ) );
        add_item( menu, MID_CLOSE, T( CLOSE ) );
        popup_below( hwnd, menu, SHORT1FROMMP( mp1 ) );
        return( (MRESULT)TRUE );
    }
    case WM_COMMAND: {
        ULONG id = SHORT1FROMMP( mp1 );
        if( id >= MID_OBJECT && id < MID_OBJECT + n_menu_objects ) {
            /* Through the class library: in the shell's own process,
             * WinOpenObject changes only the records. */
            WPObject *o = _wpclsQueryObject( _WPObject, menu_objects[id - MID_OBJECT] );
            if( o ) { _wpViewObject( o, NULLHANDLE, OPEN_DEFAULT, 0 ); _wpUnlockObject( o ); }
        } else if( id == MID_COLORS || id == MID_WALLPAPERS ) {
            palette_open( WinQueryAnchorBlock( hwnd ), id == MID_WALLPAPERS );
        } else if( id == MID_SHUTDOWN ) {
            wrp_wps_shut_down( hwnd );
        } else if( id >= MID_ENTRY && id < MID_ENTRY + n_listed ) {
            WinSwitchToProgram( listed[id - MID_ENTRY] );
        } else if( picked_frame && WinIsWindow( WinQueryAnchorBlock( hwnd ), picked_frame ) ) {
            HWND frame = picked_frame;
            if( id == MID_RESTORE ) WinSetWindowPos( frame, HWND_TOP, 0, 0, 0, 0, SWP_RESTORE | SWP_ACTIVATE | SWP_ZORDER );
            else if( id == MID_MINIMIZE ) WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_MINIMIZE );
            else if( id == MID_CLOSE ) WinPostMsg( frame, WM_CLOSE, 0, 0 );
        }
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The Task Bar's height: the desktop's view leaves it free. */
ULONG taskbar_height( void )
{
    return( BAR_CY );
}

/* The Task Bar opened (once); NULLHANDLE when the shell may not have one. */
HWND taskbar_open( HAB hab )
{
    ULONG fl = 0;
    LONG  cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), cy = WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN );
    if( bar_frame ) return( bar_frame );
    WinRegisterClass( hab, BAR_CLASS, bar_proc, CS_SIZEREDRAW, 0 );
    if( !( bar_frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, BAR_CLASS, T( TASK_BAR ), 0, NULLHANDLE, 0, &bar_client ) ) )
        return( NULLHANDLE );
    WinSetWindowPos( bar_frame, HWND_TOP, 0, cy - BAR_CY, cx, BAR_CY, SWP_MOVE | SWP_SIZE );
    if( WrpSetTaskbarWindow( bar_frame, WRP_EDGE_TOP, BAR_CY ) != NO_ERROR ) {
        WinDestroyWindow( bar_frame );
        bar_frame = NULLHANDLE;
        return( NULLHANDLE );
    }
    read_entries();
    WinShowWindow( bar_frame, TRUE );
    WinStartTimer( hab, bar_client, TID_CLOCK, CLOCK_MS );
    return( bar_frame );
}
