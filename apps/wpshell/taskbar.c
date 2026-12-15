/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * taskbar.c - the Workplace Shell's Task Bar (ADR-0192): a bar across the
 * top of the screen, kept above every other frame (WrpSetTaskbarWindow;
 * maximized frames stay below it, the session's work area). Left to right:
 *
 * - **Warpine**: a menu of the Productivity folder's objects, the Drives
 *   folder, the Trash Bin, the LaunchPad and Shut down;
 * - **Window List**: the session's programs, one to switch to;
 * - a button for each program in the switch list (the active one shown
 *   pressed): a click switches to it, or minimizes it when it is active;
 *   button 2 offers Restore, Minimize and Close;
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

#define BAR_CLASS     "WrpTaskBar"
#define BAR_CY        28
#define MENU_CX       96
#define LIST_CX       104
#define CLOCK_CX      64
#define BUTTON_MAX_CX 180
#define GAP           4
#define MAX_ENTRIES   64
#define TID_CLOCK     1
#define CLOCK_MS      30000
/* Menu ids: the Warpine menu's objects from MID_OBJECT, the Window List's
 * entries from MID_ENTRY, a button's commands. */
#define MID_OBJECT    0x6000
#define MID_SHUTDOWN  0x6100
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
 * BRAND_FACE is only the fallback when they cannot be loaded. */
#define ID_BRAND      100
#define ID_BRAND_MASK 101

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
    LONG room = width - MENU_CX - LIST_CX - CLOCK_CX - 4 * GAP;
    LONG cx = n_entries ? room / (LONG)n_entries : BUTTON_MAX_CX;
    return( cx > BUTTON_MAX_CX ? BUTTON_MAX_CX : cx < 24 ? 24 : cx );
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
    HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
    LONG  x, cx, i;
    HWND  active = WinQueryActiveWindow( HWND_DESKTOP );
    DATETIME dt;
    char  clock[8];
    WinQueryWindowRect( hwnd, &r );
    WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
    b.yBottom = 2;
    b.yTop = r.yTop - 2;
    b.xLeft = GAP;
    b.xRight = b.xLeft + MENU_CX;
    draw_brand_button( hps, &b );
    b.xLeft = b.xRight + GAP;
    b.xRight = b.xLeft + LIST_CX;
    draw_button( hps, &b, "Window List", FALSE );
    x = b.xRight + GAP;
    cx = button_cx( r.xRight );
    for( i = 0; i < (LONG)n_entries; i++ ) {
        b.xLeft = x + i * cx;
        b.xRight = b.xLeft + cx - 2;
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
    SWP swp;
    LONG y = 0;
    if( WinQueryWindowPos( menu, &swp ) && swp.cy > 0 ) y = -swp.cy;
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
    add_item( menu, MID_OBJECT + n_menu_objects, _wpQueryTitle( obj ) );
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
    add_item( menu, MID_SHUTDOWN, "Shut ~down..." );
    popup_below( hwnd, menu, GAP );
}

/* The Window List: from its button, or for Ctrl+Esc in any program
 * (WM_WRPWINDOWLIST), when the bar is made active first so that the keys
 * reach the menu. */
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

/* The program button under x, or -1. */
static LONG entry_at( HWND hwnd, LONG x )
{
    RECTL r;
    LONG  left = GAP + MENU_CX + GAP + LIST_CX + GAP, cx;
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

/* Shut down, as the desktop's menu does (ADR-0190): once confirmed, the
 * session marked for recording (ADR-0199, WPSCLS.DLL), every other program
 * is asked to save and close, then the shell ends. */
extern void wrp_wps_mark_session( void );
extern void wrp_wps_quit_after_programs( HWND frame );
static void shut_down( HWND hwnd )
{
    ULONG i;
    if( WinMessageBox( HWND_DESKTOP, hwnd, "Close every program and end the session's desktop?", "Shut down", 0,
                       MB_YESNO | MB_ICONQUESTION | MB_MOVEABLE ) != MBID_YES ) return;
    wrp_wps_mark_session();
    read_entries();
    for( i = 0; i < n_entries; i++ ) {
        WinPostMsg( entries[i].swctl.hwnd, WM_SAVEAPPLICATION, 0, 0 );
        WinPostMsg( entries[i].swctl.hwnd, WM_CLOSE, 0, 0 );
    }
    /* Once they have closed: the shell answers them meanwhile. */
    wrp_wps_quit_after_programs( hwnd );
}

static MRESULT EXPENTRY bar_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT:
        paint( hwnd );
        return( 0 );
    case WM_WRPWINDOWLIST:
        WinSetActiveWindow( HWND_DESKTOP, bar_frame );
        window_list( bar_client );
        return( 0 );
    case WM_TIMER:
    case WM_WRPSWITCHCHANGED:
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
        add_item( menu, MID_RESTORE, "~Restore" );
        add_item( menu, MID_MINIMIZE, "Mi~nimize" );
        add_item( menu, MID_CLOSE, "~Close" );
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
        } else if( id == MID_SHUTDOWN ) {
            shut_down( hwnd );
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
    if( !( bar_frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, BAR_CLASS, "Task Bar", 0, NULLHANDLE, 0, &bar_client ) ) )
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
