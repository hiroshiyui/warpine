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
    draw_button( hps, &b, "Warpine", FALSE );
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
    WinPopupMenu( hwnd, hwnd, menu, GAP, 0, 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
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
    WinPopupMenu( hwnd, hwnd, menu, GAP + MENU_CX + GAP, 0, 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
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

/* Shut down, as the desktop's menu does (ADR-0190): once confirmed, every
 * other program is asked to save and close, then the shell ends. */
static void shut_down( HWND hwnd )
{
    ULONG i;
    if( WinMessageBox( HWND_DESKTOP, hwnd, "Close every program and end the session's desktop?", "Shut down", 0,
                       MB_YESNO | MB_ICONQUESTION | MB_MOVEABLE ) != MBID_YES ) return;
    read_entries();
    for( i = 0; i < n_entries; i++ ) {
        WinPostMsg( entries[i].swctl.hwnd, WM_SAVEAPPLICATION, 0, 0 );
        WinPostMsg( entries[i].swctl.hwnd, WM_CLOSE, 0, 0 );
    }
    WinPostMsg( hwnd, WM_QUIT, 0, 0 );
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
        WinPopupMenu( hwnd, hwnd, menu, SHORT1FROMMP( mp1 ), 0, 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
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
