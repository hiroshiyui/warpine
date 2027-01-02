/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wplaunch.c - WPLaunchPad, the LaunchPad (<WP_LAUNCHPAD>, ADR-0192): a
 * small floating bar of object buttons, in the Warp 3/4 look.
 *
 * - A button is an object's handle; the bar's frame is as wide as its
 *   buttons. A click opens the object (its default view), or switches to
 *   the running program a program object's button stands for: one whose
 *   switch-list title starts with the object's title (Warpine's own
 *   matching, unverified), marked by a bar under its icon. Button 2 offers
 *   Remove from LaunchPad and Close.
 * - The bar has no title bar, as Warp's LaunchPad (Warpine's reading of
 *   it, unverified): a thin border and a grip at its left end, by which
 *   it is dragged; where it was left is kept with the object's state.
 * - An object dropped on the bar, or on the LaunchPad object, gets a
 *   button at the end; the buttons are kept with the object's state, and
 *   OBJECTS=<ID>,<ID>,… sets them up.
 * - The running marks are read again every two seconds.
 * - Drawers (round six): each button has a drawer, a column of up to
 *   eight objects opening above it from the small arrow over its icon
 *   (Warp 4's LaunchPad has them; their look and placement here are
 *   Warpine's own). An object dropped on the arrow or on the open drawer
 *   goes in it; a click on a drawer's object opens it and closes the
 *   drawer; Esc, another drawer, a button or the bar's end closes it.
 *   The drawers are kept with the object's state, a versioned record of
 *   their own (a LaunchPad saved before has empty drawers).
 * - A file dropped on a program object's button starts the program with
 *   it: the drop goes to the program object (wpDragOver / wpDrop), as on
 *   the object itself; a drop on any other button adds a button.
 * The code is Warpine's own.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_WINWORKPLACE
#define INCL_WINSWITCHLIST
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include "wplaunch.ih"
#include <wppgm.h>
#include "wpsint.h"

#define LP_CLASS       "WPLaunchPad"
#define LP_KEY_HANDLES 1
#define LP_KEY_PLACE   2
#define LP_KEY_DRAWERS 3
/* The drawers' record: this version, then each button's count and handles. */
#define DRAWERS_VERSION 1
#define DRAWER_MAX     8
#define DRAWER_CLASS   "WrpLaunchPadDrawer"
#define QW_DRAWER_OBJ  0
#define QW_DRAWER_BTN  sizeof( PVOID )
/* The strip above the buttons holding their drawers' arrows. */
#define ARROW_CY       8
#define MID_DRAWER_REMOVE 0x4E12
#define BAR_CLASS      "WrpLaunchPadBar"
#define QW_BAR_OBJ     0
/* The bar's use item (USAGE_OPENVIEW), after its object and its button's
 * handle. */
#define QW_BAR_USE     ( sizeof( PVOID ) + sizeof( ULONG ) )
/* What its last picture showed (bar_look). */
#define QW_BAR_LOOK    ( 2 * sizeof( PVOID ) + sizeof( ULONG ) )
#define BAR_WORDS      ( QW_BAR_LOOK + sizeof( ULONG ) )
#define BUTTON_CX      44
#define BUTTON_CY      44
#define ICON_AT        6
#define MAX_BUTTONS    32
#define REFRESH_MS     2000
#define TID_REFRESH    1
#define MID_REMOVE     0x4E10
#define MID_CLOSE      0x4E11
#define GRIP_CX        10
#define NO_BUTTON      0xFFFFFFFFUL
#define LOOK_START     2166136261UL

/* A drag of the bar by its grip: one at a time in a process, as the
 * pointer is captured for it. */
static HWND   dragged;
static POINTL drag_from;
static SWP    drag_start;

/* The object of button `i` (locked), or NULL. */
static WPObject *button_object( WPLaunchPadData *d, ULONG i )
{
    return( i < d->count ? _wpclsQueryObject( _WPObject, d->handles[i] ) : NULL );
}

/* The switch-list entry of the program `obj` stands for, when it runs:
 * the first whose title starts with the object's title, as it is or as it
 * is shown (the program shows its name in the same language). */
static HSWITCH running_entry( WPObject *obj )
{
    HAB      hab = WinQueryAnchorBlock( HWND_DESKTOP );
    PSWBLOCK sw;
    ULONG    n, size, i;
    HSWITCH  found = NULLHANDLE;
    PSZ      title, shown;
    if( !_somIsA( obj, _WPProgram ) || !( title = _wpQueryTitle( obj ) ) || !*title ) return( NULLHANDLE );
    shown = wrp_wps_shown_title( obj );
    n = WinQuerySwitchList( hab, NULL, 0 );
    size = sizeof( SWBLOCK ) + n * sizeof( SWENTRY );
    if( !n || !( sw = (PSWBLOCK)malloc( size ) ) ) return( NULLHANDLE );
    n = WinQuerySwitchList( hab, sw, size );
    for( i = 0; i < n && !found; i++ ) {
        if( strnicmp( sw->aswentry[i].swctl.szSwtitle, title, strlen( title ) ) == 0
            || strnicmp( sw->aswentry[i].swctl.szSwtitle, shown, strlen( shown ) ) == 0 ) found = sw->aswentry[i].hswitch;
    }
    free( sw );
    return( found );
}

static void bar_size( WPLaunchPadData *d, LONG *cx, LONG *cy )
{
    *cx = GRIP_CX + (LONG)( d->count ? d->count : 1 ) * BUTTON_CX;
    *cy = BUTTON_CY + ARROW_CY;
}

/* Whether client y is in the arrows' strip above the buttons. */
static BOOL in_arrows( LONG y )
{
    return( y >= BUTTON_CY );
}

/* The object of drawer `b`'s entry `k` (locked), or NULL. */
static WPObject *drawer_object( WPLaunchPadData *d, ULONG b, ULONG k )
{
    if( b >= d->count || k >= d->drawerCount[b] ) return( NULL );
    return( _wpclsQueryObject( _WPObject, d->drawers[b * DRAWER_MAX + k] ) );
}

/* A small triangle centred at x, its base at y: pointing up (a closed
 * drawer) or down (the open one). */
static void arrow( HPS hps, LONG x, LONG y, BOOL up )
{
    LONG k;
    for( k = 0; k < 4; k++ ) {
        LONG  w = up ? 3 - k : k;
        RECTL r;
        r.xLeft = x - w;
        r.yBottom = y + k;
        r.xRight = x + w + 1;
        r.yTop = y + k + 1;
        WinFillRect( hps, &r, SYSCLR_BUTTONDARK );
    }
}

static void close_drawer( WPLaunchPadData *d )
{
    HWND w = d->drawer;
    if( !w ) return;
    d->drawer = NULLHANDLE;
    WinDestroyWindow( w );
}

/* The button under client x, or NO_BUTTON (the grip). */
static ULONG button_at( LONG x )
{
    return( x < GRIP_CX ? NO_BUTTON : (ULONG)( x - GRIP_CX ) / BUTTON_CX );
}

/* A raised edge around r, the Warp look's light top-left, dark
 * bottom-right. */
static void raised( HPS hps, RECTL r )
{
    POINTL p;
    GpiSetColor( hps, SYSCLR_BUTTONLIGHT );
    p.x = r.xLeft; p.y = r.yBottom; GpiMove( hps, &p );
    p.y = r.yTop - 1; GpiLine( hps, &p );
    p.x = r.xRight - 1; GpiLine( hps, &p );
    GpiSetColor( hps, SYSCLR_BUTTONDARK );
    p.y = r.yBottom; GpiLine( hps, &p );
    p.x = r.xLeft; GpiLine( hps, &p );
}

/* The frame fitted to its buttons. */
static void fit_bar( WPLaunchPad *lp )
{
    WPLaunchPadData *d = WPLaunchPadGetData( lp );
    RECTL            r;
    LONG             cx, cy;
    if( !d->bar ) return;
    bar_size( d, &cx, &cy );
    r.xLeft = r.yBottom = 0;
    r.xRight = cx;
    r.yTop = cy;
    WinCalcFrameRect( d->bar, &r, FALSE );
    WinSetWindowPos( d->bar, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE );
    WinInvalidateRect( d->bar, NULL, TRUE );
}

/* The bar's use item taken from its client's window words, once: the
 * bar's thread (WM_DESTROY) and the thread freeing its object
 * (wpUnInitData) may both reach for it (code review, round four), and
 * only the one that took it frees it. */
static PUSEITEM take_bar_use( HWND client )
{
    PUSEITEM u;
    DosEnterCritSec();
    u = (PUSEITEM)WinQueryWindowPtr( client, QW_BAR_USE );
    if( u ) WinSetWindowPtr( client, QW_BAR_USE, NULL );
    DosExitCritSec();
    return( u );
}

/* The drawer's row under client y (rows from the top), or NO_BUTTON. */
static ULONG drawer_row( WPLaunchPadData *d, ULONG b, LONG y )
{
    ULONG n = b < d->count ? d->drawerCount[b] : 0, rows = n ? n : 1, row;
    if( y < 0 || y >= (LONG)( rows * BUTTON_CY ) ) return( NO_BUTTON );
    row = ( rows * BUTTON_CY - 1 - (ULONG)y ) / BUTTON_CY;
    return( row < n ? row : NO_BUTTON );
}

static MRESULT EXPENTRY drawer_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPLaunchPad     *lp = (WPLaunchPad *)WinQueryWindowPtr( hwnd, QW_DRAWER_OBJ );
    WPLaunchPadData *d = lp ? WPLaunchPadGetData( lp ) : NULL;
    ULONG            b = WinQueryWindowULong( hwnd, QW_DRAWER_BTN );
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        ULONG k, n = d && b < d->count ? d->drawerCount[b] : 0;
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
        raised( hps, r );
        for( k = 0; k < n; k++ ) {
            WPObject *obj = drawer_object( d, b, k );
            if( !obj ) continue;
            WinDrawPointer( hps, ICON_AT, r.yTop - (LONG)( k + 1 ) * BUTTON_CY + ICON_AT, _wpQueryIcon( obj ), DP_NORMAL );
            _wpUnlockObject( obj );
        }
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_BUTTON1UP: {
        ULONG     k = d ? drawer_row( d, b, SHORT2FROMMP( mp1 ) ) : NO_BUTTON;
        WPObject *obj = d && k != NO_BUTTON ? drawer_object( d, b, k ) : NULL;
        if( obj ) {
            _wpViewObject( obj, NULLHANDLE, OPEN_DEFAULT, 0 );
            _wpUnlockObject( obj );
        }
        if( d ) close_drawer( d );
        return( (MRESULT)TRUE );
    }
    case WM_BUTTON2UP: {
        HWND     menu;
        MENUITEM mi;
        ULONG    k = d ? drawer_row( d, b, SHORT2FROMMP( mp1 ) ) : NO_BUTTON;
        if( k == NO_BUTTON || !( menu = WinCreateMenu( HWND_DESKTOP, NULL ) ) ) return( (MRESULT)TRUE );
        memset( &mi, 0, sizeof( mi ) );
        mi.iPosition = MIT_END;
        mi.afStyle = MIS_TEXT;
        mi.id = MID_DRAWER_REMOVE;
        WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Remove from drawer" ) ) );
        /* By handle: the drawer may change while the menu is open. */
        WinSetWindowULong( hwnd, QW_DRAWER_BTN + sizeof( ULONG ), d->drawers[b * DRAWER_MAX + k] );
        wrp_wps_popup( menu );
        WinPopupMenu( hwnd, hwnd, menu, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ), 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
        return( (MRESULT)TRUE );
    }
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == MID_DRAWER_REMOVE && lp && b < d->count ) {
            ULONG h = WinQueryWindowULong( hwnd, QW_DRAWER_BTN + sizeof( ULONG ) ), k;
            for( k = 0; h && k < d->drawerCount[b]; k++ ) {
                if( d->drawers[b * DRAWER_MAX + k] == h ) { _wpRemoveFromDrawer( lp, b, k ); break; }
            }
        }
        return( 0 );
    case WM_CHAR:
        if( !( SHORT1FROMMP( mp1 ) & KC_KEYUP ) && ( SHORT1FROMMP( mp1 ) & KC_VIRTUALKEY ) && SHORT2FROMMP( mp2 ) == VK_ESC ) {
            if( d ) close_drawer( d );
            return( (MRESULT)TRUE );
        }
        break;
    case DM_DRAGOVER:
        return( lp ? _wpDragOver( lp, NULLHANDLE, (PDRAGINFO)mp1 ) : MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    case DM_DROP: {
        PDRAGINFO di = (PDRAGINFO)mp1;
        USHORT    i, n;
        if( !lp || !DrgAccessDraginfo( di ) ) return( 0 );
        n = (USHORT)DrgQueryDragitemCount( di );
        for( i = 0; i < n; i++ ) {
            BOOL      awoken;
            WPObject *obj = wrp_wps_drag_object( di, DrgQueryDragitemPtr( di, i ), &awoken );
            if( obj ) {
                _wpAddToDrawer( lp, b, obj );
                if( awoken ) _wpUnlockObject( obj );
            }
            wrp_wps_end_conversation( DrgQueryDragitemPtr( di, i ), obj != NULL );
        }
        DrgDeleteDraginfoStrHandles( di );
        DrgFreeDraginfo( di );
        return( 0 );
    }
    case WM_DESTROY:
        if( d && d->drawer == WinQueryWindow( hwnd, QW_PARENT ) ) d->drawer = NULLHANDLE;
        break;
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The open drawer's window sized to its objects (at least a row, to drop
 * on). */
static void fit_drawer( WPLaunchPadData *d )
{
    RECTL r;
    ULONG n;
    if( !d->drawer || d->drawerButton >= d->count ) return;
    n = d->drawerCount[d->drawerButton];
    r.xLeft = r.yBottom = 0;
    r.xRight = BUTTON_CX;
    r.yTop = (LONG)( n ? n : 1 ) * BUTTON_CY;
    WinCalcFrameRect( d->drawer, &r, FALSE );
    WinSetWindowPos( d->drawer, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE );
    WinInvalidateRect( d->drawer, NULL, TRUE );
}

/* Drawer `b` opened above its button (another one closed first), or
 * closed when it is the open one. */
static void toggle_drawer( WPLaunchPad *lp, HWND bar_client, ULONG b )
{
    WPLaunchPadData *d = WPLaunchPadGetData( lp );
    ULONG            fl = FCF_BORDER;
    HWND             client;
    POINTL           at;
    BOOL             was = d->drawer && d->drawerButton == b;
    close_drawer( d );
    WinInvalidateRect( bar_client, NULL, FALSE );
    if( was || b >= d->count ) return;
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), DRAWER_CLASS, drawer_proc, CS_SIZEREDRAW,
                      sizeof( PVOID ) + 2 * sizeof( ULONG ) );
    if( !( d->drawer = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, DRAWER_CLASS, "", 0, NULLHANDLE, 0, &client ) ) ) return;
    d->drawerButton = b;
    WinSetWindowPtr( client, QW_DRAWER_OBJ, lp );
    WinSetWindowULong( client, QW_DRAWER_BTN, b );
    fit_drawer( d );
    /* Its bottom-left corner on the bar's top edge, over the button. */
    at.x = GRIP_CX + (LONG)b * BUTTON_CX;
    at.y = BUTTON_CY + ARROW_CY;
    WinMapWindowPoints( bar_client, HWND_DESKTOP, &at, 1 );
    WinSetWindowPos( d->drawer, HWND_TOP, at.x, at.y, 0, 0, SWP_MOVE | SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE );
}

/* The button a drop at desktop point (x, y) on the bar falls on, or
 * NO_BUTTON; *on_arrow: on its drawer's arrow. */
static ULONG drop_button( HWND client, LONG x, LONG y, BOOL *on_arrow )
{
    POINTL p;
    p.x = x;
    p.y = y;
    WinMapWindowPoints( HWND_DESKTOP, client, &p, 1 );
    *on_arrow = in_arrows( p.y );
    return( button_at( p.x ) );
}

/* What a button shows that changes without the bar's doing, its icon and
 * whether its program runs, put to `look`, the buttons' before it (FNV-1a). */
static ULONG button_look( ULONG look, HPOINTER icon, BOOL runs )
{
    look = ( look ^ (ULONG)icon ) * 16777619UL;
    return( ( look ^ ( runs ? 1UL : 0UL ) ) * 16777619UL );
}

/* What the bar shows now, as its picture notes it (QW_BAR_LOOK). */
static ULONG bar_look( WPLaunchPadData *d )
{
    ULONG i, look = LOOK_START;
    for( i = 0; d && i < d->count; i++ ) {
        WPObject *obj = button_object( d, i );
        look = button_look( look, obj ? _wpQueryIcon( obj ) : NULLHANDLE, obj && running_entry( obj ) );
        if( obj ) _wpUnlockObject( obj );
    }
    return( look );
}

static MRESULT EXPENTRY bar_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPLaunchPad     *lp = (WPLaunchPad *)WinQueryWindowPtr( hwnd, QW_BAR_OBJ );
    WPLaunchPadData *d = lp ? WPLaunchPadGetData( lp ) : NULL;
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        ULONG i, look = LOOK_START;
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
        raised( hps, r );
        {
            /* The grip: two raised ridges. */
            RECTL g = { 3, 4, 5, r.yTop - 4 };
            raised( hps, g );
            g.xLeft = 6; g.xRight = 8;
            raised( hps, g );
        }
        for( i = 0; d && i < d->count; i++ ) {
            WPObject *obj = button_object( d, i );
            LONG      at = GRIP_CX + (LONG)i * BUTTON_CX;
            HPOINTER  icon = obj ? _wpQueryIcon( obj ) : NULLHANDLE;
            BOOL      runs = obj && running_entry( obj );
            look = button_look( look, icon, runs );
            if( !obj ) continue;
            WinDrawPointer( hps, at + ICON_AT, ICON_AT + 2, icon, DP_NORMAL );
            if( runs ) {
                /* Running: a bar under the icon. */
                RECTL m = { at + ICON_AT + 8, 1, at + ICON_AT + 24, 4 };
                WinFillRect( hps, &m, SYSCLR_BUTTONDARK );
            }
            /* Its drawer's arrow, pointing down while the drawer is open. */
            arrow( hps, at + BUTTON_CX / 2, BUTTON_CY + 1, !( d->drawer && d->drawerButton == i ) );
            _wpUnlockObject( obj );
        }
        WinEndPaint( hps );
        WinSetWindowULong( hwnd, QW_BAR_LOOK, look );
        return( 0 );
    }
    case WM_BUTTON1DOWN:
        /* The grip: the bar follows the pointer until the button is let go.
         * From the message's own position, not the pointer's now: a press
         * handled late (a busy machine) left the bar short of the pointer. */
        if( button_at( SHORT1FROMMP( mp1 ) ) == NO_BUTTON && WinSetCapture( HWND_DESKTOP, hwnd ) ) {
            dragged = hwnd;
            WinQueryMsgPos( WinQueryAnchorBlock( hwnd ), &drag_from );
            WinQueryWindowPos( WinQueryWindow( hwnd, QW_PARENT ), &drag_start );
            return( (MRESULT)TRUE );
        }
        break;
    case WM_MOUSEMOVE:
        if( dragged == hwnd ) {
            POINTL p;
            WinQueryMsgPos( WinQueryAnchorBlock( hwnd ), &p );
            WinSetWindowPos( WinQueryWindow( hwnd, QW_PARENT ), NULLHANDLE, drag_start.x + p.x - drag_from.x,
                             drag_start.y + p.y - drag_from.y, 0, 0, SWP_MOVE );
        }
        break;
    case WM_BUTTON1UP: {
        ULONG     i = button_at( SHORT1FROMMP( mp1 ) );
        WPObject *obj;
        if( dragged == hwnd ) {
            SWP s;
            dragged = NULLHANDLE;
            WinSetCapture( HWND_DESKTOP, NULLHANDLE );
            WinQueryWindowPos( WinQueryWindow( hwnd, QW_PARENT ), &s );
            if( d ) {
                d->barX = s.x;
                d->barY = s.y;
                d->placed = TRUE;
                _wpSaveDeferred( lp );
            }
            return( (MRESULT)TRUE );
        }
        if( d && i < d->count && in_arrows( SHORT2FROMMP( mp1 ) ) ) {
            toggle_drawer( lp, hwnd, i );
            return( (MRESULT)TRUE );
        }
        if( d ) close_drawer( d );
        obj = d ? button_object( d, i ) : NULL;
        if( obj ) {
            HSWITCH sw = running_entry( obj );
            if( sw && !( WinGetKeyState( HWND_DESKTOP, VK_SHIFT ) & 0x8000 ) ) WinSwitchToProgram( sw );
            else _wpViewObject( obj, NULLHANDLE, OPEN_DEFAULT, 0 );
            _wpUnlockObject( obj );
        }
        return( (MRESULT)TRUE );
    }
    case WM_BUTTON2UP: {
        HWND     menu = WinCreateMenu( HWND_DESKTOP, NULL );
        MENUITEM mi;
        ULONG    i = button_at( SHORT1FROMMP( mp1 ) );
        if( !menu || !d ) return( (MRESULT)TRUE );
        memset( &mi, 0, sizeof( mi ) );
        mi.iPosition = MIT_END;
        mi.afStyle = MIS_TEXT;
        if( i < d->count ) {
            mi.id = MID_REMOVE;
            WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Remove from LaunchPad" ) ) );
        }
        /* With no title bar, the bar is closed from here. */
        mi.id = MID_CLOSE;
        WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Close" ) ) );
        /* The button's object, by handle: the buttons may change while the
         * menu is open (code review 2026-12-12). */
        WinSetWindowULong( hwnd, sizeof( PVOID ), i < d->count ? d->handles[i] : 0 );
        wrp_wps_popup( menu );
        WinPopupMenu( hwnd, hwnd, menu, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ), 0, PU_NONE | PU_MOUSEBUTTON1 | PU_KEYBOARD );
        return( (MRESULT)TRUE );
    }
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == MID_REMOVE && lp ) {
            ULONG h = WinQueryWindowULong( hwnd, sizeof( PVOID ) ), i;
            WPLaunchPadData *ld = WPLaunchPadGetData( lp );
            for( i = 0; h && i < ld->count; i++ ) if( ld->handles[i] == h ) { _wpRemoveFromLaunchPad( lp, i ); break; }
        }
        else if( SHORT1FROMMP( mp1 ) == MID_CLOSE ) WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        return( 0 );
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) == TID_REFRESH ) {
            /* Painted only when it shows something else: an idle desktop
             * draws nothing. */
            if( bar_look( d ) != WinQueryWindowULong( hwnd, QW_BAR_LOOK ) ) WinInvalidateRect( hwnd, NULL, FALSE );
            return( 0 );
        }
        break;
    case DM_DRAGOVER: {
        /* Over a program object's button: as the program object takes it
         * (a file starts it), or, what it refuses, as the bar does (code
         * review 2026-12-14: an object dropped there made no button);
         * elsewhere a button, or the drawer, for it. */
        PDRAGINFO di = (PDRAGINFO)mp1;
        BOOL      on_arrow;
        ULONG     b;
        WPObject *obj;
        MRESULT   mr;
        /* Read as the drag's target reads it while it passes over: the
         * drop frees it (DM_DROP). */
        if( !lp || !di ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
        b = drop_button( hwnd, di->xDrop, di->yDrop, &on_arrow );
        obj = !on_arrow ? button_object( d, b ) : NULL;
        mr = obj && _somIsA( obj, _WPProgram ) ? _wpDragOver( obj, NULLHANDLE, di ) : MRFROM2SHORT( DOR_NEVERDROP, 0 );
        if( SHORT1FROMMR( mr ) != DOR_DROP ) mr = _wpDragOver( lp, NULLHANDLE, di );
        if( obj ) _wpUnlockObject( obj );
        return( mr );
    }
    case DM_DROP: {
        PDRAGINFO di = (PDRAGINFO)mp1;
        USHORT    i, n;
        BOOL      on_arrow;
        ULONG     b;
        WPObject *prog;
        if( !lp || !DrgAccessDraginfo( di ) ) return( 0 );
        n = (USHORT)DrgQueryDragitemCount( di );
        b = drop_button( hwnd, di->xDrop, di->yDrop, &on_arrow );
        prog = !on_arrow ? button_object( d, b ) : NULL;
        /* The program takes it only as it said over its button. */
        if( prog && ( !_somIsA( prog, _WPProgram ) || SHORT1FROMMR( _wpDragOver( prog, NULLHANDLE, di ) ) != DOR_DROP ) ) {
            _wpUnlockObject( prog );
            prog = NULL;
        }
        for( i = 0; i < n; i++ ) {
            PDRAGITEM it = DrgQueryDragitemPtr( di, i );
            LONG      rc = RC_DROP_ERROR;
            if( !prog && on_arrow && b < d->count ) {
                BOOL      awoken;
                WPObject *obj = wrp_wps_drag_object( di, it, &awoken );
                if( obj ) {
                    _wpAddToDrawer( lp, b, obj );
                    if( awoken ) _wpUnlockObject( obj );
                    rc = RC_DROP_ITEMCOMPLETE;
                }
            }
            else rc = LONGFROMMR( _wpDrop( prog ? prog : (WPObject *)lp, NULLHANDLE, di, it ) );
            wrp_wps_end_conversation( it, rc != RC_DROP_ERROR );
        }
        if( prog ) _wpUnlockObject( prog );
        DrgDeleteDraginfoStrHandles( di );
        DrgFreeDraginfo( di );
        return( 0 );
    }
    case WM_CLOSE:
        /* Its view closed (wpClose): the bar goes, not the program. */
        WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        return( 0 );
    case WM_DESTROY: {
        PUSEITEM u = take_bar_use( hwnd );
        if( lp && u ) {
            _wpDeleteFromObjUseList( lp, u );
            _wpFreeMem( lp, (PBYTE)u );
        }
        if( dragged == hwnd ) {
            dragged = NULLHANDLE;
            WinSetCapture( HWND_DESKTOP, NULLHANDLE );
        }
        if( d ) {
            close_drawer( d );
            d->bar = NULLHANDLE;
        }
        break;
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The bar, made when it is not open. */
static HWND open_bar( WPLaunchPad *lp )
{
    WPLaunchPadData *d = WPLaunchPadGetData( lp );
    /* No title bar: a thin border (Warpine's reading of Warp's look). */
    ULONG            fl = FCF_BORDER;
    HWND             client;
    if( d->bar ) {
        WinSetWindowPos( d->bar, HWND_TOP, 0, 0, 0, 0, SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE );
        return( d->bar );
    }
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), BAR_CLASS, bar_proc, CS_SIZEREDRAW, BAR_WORDS );
    if( !( d->bar = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, BAR_CLASS, _wpQueryTitle( lp ), 0, NULLHANDLE, 0, &client ) ) )
        return( NULLHANDLE );
    WinSetWindowPtr( client, QW_BAR_OBJ, lp );
    /* An open view of its object (round four): wpClose closes it, and a
     * free on another thread reaches it. */
    {
        PUSEITEM  u = (PUSEITEM)_wpAllocMem( lp, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
        if( u ) {
            PVIEWITEM v = (PVIEWITEM)( u + 1 );
            memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
            u->type = USAGE_OPENVIEW;
            v->view = OPEN_DEFAULT;
            v->handle = d->bar;
            _wpAddToObjUseList( lp, u );
            WinSetWindowPtr( client, QW_BAR_USE, u );
        }
        _wpRegisterView( lp, d->bar, NULL );
    }
    fit_bar( lp );
    /* Where it was left, else centred near the bottom of the screen
     * (Warpine's choice, unverified). */
    if( d->placed ) {
        WinSetWindowPos( d->bar, HWND_TOP, d->barX, d->barY, 0, 0, SWP_MOVE );
    } else {
        SWP s;
        WinQueryWindowPos( d->bar, &s );
        WinSetWindowPos( d->bar, HWND_TOP, ( WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ) - s.cx ) / 2, 8, 0, 0, SWP_MOVE );
    }
    WinShowWindow( d->bar, TRUE );
    WinStartTimer( WinQueryAnchorBlock( HWND_DESKTOP ), client, TID_REFRESH, REFRESH_MS );
    return( d->bar );
}

/* ---- WPLaunchPad ---- */

SOM_Scope BOOL SOMLINK wplp_wpAddToLaunchPad( WPLaunchPad *somSelf, WPObject *Object )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    HOBJECT          h;
    ULONG            i;
    if( !Object || Object == (WPObject *)somSelf || !( h = _wpQueryHandle( Object ) ) || d->count >= MAX_BUTTONS ) return( FALSE );
    for( i = 0; i < d->count; i++ ) if( d->handles[i] == h ) return( FALSE );
    d->drawerCount[d->count] = 0;
    d->handles[d->count++] = h;
    _wpSaveDeferred( somSelf );
    fit_bar( somSelf );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wplp_wpRemoveFromLaunchPad( WPLaunchPad *somSelf, ULONG ulIndex )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    if( ulIndex >= d->count ) return( FALSE );
    close_drawer( d );
    memmove( &d->handles[ulIndex], &d->handles[ulIndex + 1], ( d->count - ulIndex - 1 ) * sizeof( d->handles[0] ) );
    /* Its drawer goes with it; those after it move down with theirs. */
    memmove( &d->drawerCount[ulIndex], &d->drawerCount[ulIndex + 1], ( d->count - ulIndex - 1 ) * sizeof( d->drawerCount[0] ) );
    memmove( &d->drawers[ulIndex * DRAWER_MAX], &d->drawers[( ulIndex + 1 ) * DRAWER_MAX],
             ( d->count - ulIndex - 1 ) * DRAWER_MAX * sizeof( d->drawers[0] ) );
    d->count--;
    _wpSaveDeferred( somSelf );
    fit_bar( somSelf );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wplp_wpQueryLaunchPadObjects( WPLaunchPad *somSelf, PULONG pulHandles, ULONG cMax )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    ULONG            i;
    for( i = 0; pulHandles && i < d->count && i < cMax; i++ ) pulHandles[i] = d->handles[i];
    return( d->count );
}

SOM_Scope BOOL SOMLINK wplp_wpAddToDrawer( WPLaunchPad *somSelf, ULONG ulButton, WPObject *Object )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    HOBJECT          h;
    ULONG            k, *drawer;
    if( ulButton >= d->count || !Object || Object == (WPObject *)somSelf || !( h = _wpQueryHandle( Object ) )
        || d->drawerCount[ulButton] >= DRAWER_MAX ) return( FALSE );
    drawer = &d->drawers[ulButton * DRAWER_MAX];
    for( k = 0; k < d->drawerCount[ulButton]; k++ ) if( drawer[k] == h ) return( FALSE );
    drawer[d->drawerCount[ulButton]++] = h;
    _wpSaveDeferred( somSelf );
    if( d->drawer && d->drawerButton == ulButton ) fit_drawer( d );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wplp_wpRemoveFromDrawer( WPLaunchPad *somSelf, ULONG ulButton, ULONG ulIndex )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    ULONG           *drawer;
    if( ulButton >= d->count || ulIndex >= d->drawerCount[ulButton] ) return( FALSE );
    drawer = &d->drawers[ulButton * DRAWER_MAX];
    memmove( &drawer[ulIndex], &drawer[ulIndex + 1], ( d->drawerCount[ulButton] - ulIndex - 1 ) * sizeof( drawer[0] ) );
    d->drawerCount[ulButton]--;
    _wpSaveDeferred( somSelf );
    if( d->drawer && d->drawerButton == ulButton ) fit_drawer( d );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wplp_wpQueryDrawerObjects( WPLaunchPad *somSelf, ULONG ulButton, PULONG pulHandles, ULONG cMax )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    ULONG            k;
    if( ulButton >= d->count ) return( 0 );
    for( k = 0; pulHandles && k < d->drawerCount[ulButton] && k < cMax; k++ ) pulHandles[k] = d->drawers[ulButton * DRAWER_MAX + k];
    return( d->drawerCount[ulButton] );
}

/* OBJECTS=<ID>,<ID>,… (object IDs or hex handles): the buttons. */
SOM_Scope BOOL SOMLINK wplp_wpSetup( WPLaunchPad *somSelf, PSZ pszSetupString )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    char             v[1024], *p, *next;
    ULONG            cb = sizeof( v );
    if( !WPLaunchPad_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( !_wpScanSetupString( somSelf, pszSetupString, "OBJECTS", v, &cb ) ) return( TRUE );
    close_drawer( d );
    d->count = 0;
    for( p = v; p && *p && d->count < MAX_BUTTONS; p = next ) {
        HOBJECT h;
        if( ( next = strchr( p, ',' ) ) ) *next++ = '\0';
        h = *p == '<' ? WinQueryObject( p ) : (HOBJECT)strtoul( p, NULL, 16 );
        if( h ) {
            d->drawerCount[d->count] = 0;
            d->handles[d->count++] = h;
        }
    }
    fit_bar( somSelf );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wplp_wpSaveState( WPLaunchPad *somSelf )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    if( !WPLaunchPad_parent_WPAbstract_wpSaveState( somSelf ) ) return( FALSE );
    if( d->placed ) {
        LONG place[2];
        place[0] = d->barX;
        place[1] = d->barY;
        _wpSaveData( somSelf, LP_CLASS, LP_KEY_PLACE, (PBYTE)place, sizeof( place ) );
    }
    {
        /* The drawers: the version, then each button's count and handles. */
        ULONG rec[1 + MAX_BUTTONS * ( 1 + DRAWER_MAX )], n = 0, b, k;
        rec[n++] = DRAWERS_VERSION;
        for( b = 0; b < d->count; b++ ) {
            rec[n++] = d->drawerCount[b];
            for( k = 0; k < d->drawerCount[b]; k++ ) rec[n++] = d->drawers[b * DRAWER_MAX + k];
        }
        _wpSaveData( somSelf, LP_CLASS, LP_KEY_DRAWERS, (PBYTE)rec, n * sizeof( rec[0] ) );
    }
    return( _wpSaveData( somSelf, LP_CLASS, LP_KEY_HANDLES, (PBYTE)d->handles, d->count * sizeof( d->handles[0] ) )
            || d->count == 0 );
}

SOM_Scope BOOL SOMLINK wplp_wpRestoreState( WPLaunchPad *somSelf, ULONG ulReserved )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    ULONG            cb = sizeof( d->handles );
    if( !WPLaunchPad_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreData( somSelf, LP_CLASS, LP_KEY_HANDLES, (PBYTE)d->handles, &cb ) ) d->count = cb / sizeof( d->handles[0] );
    memset( d->drawerCount, 0, sizeof( d->drawerCount ) );
    {
        /* The drawers' record, read as far as it holds whole (stored data
         * is untrusted, ADR-0191): another version, or a count past a
         * drawer's size or past the record, ends the reading; a LaunchPad
         * saved before drawers has none. */
        ULONG rec[1 + MAX_BUTTONS * ( 1 + DRAWER_MAX )], cr = sizeof( rec ), n, at = 1, b, k;
        if( _wpRestoreData( somSelf, LP_CLASS, LP_KEY_DRAWERS, (PBYTE)rec, &cr ) && cr >= sizeof( rec[0] )
            && rec[0] == DRAWERS_VERSION ) {
            n = cr / sizeof( rec[0] );
            for( b = 0; b < d->count && at < n; b++ ) {
                ULONG c = rec[at++];
                if( c > DRAWER_MAX || at + c > n ) break;
                for( k = 0; k < c; k++ ) d->drawers[b * DRAWER_MAX + k] = rec[at++];
                d->drawerCount[b] = c;
            }
        }
    }
    {
        LONG  place[2];
        ULONG cp = sizeof( place );
        if( _wpRestoreData( somSelf, LP_CLASS, LP_KEY_PLACE, (PBYTE)place, &cp ) && cp == sizeof( place ) ) {
            d->barX = place[0];
            d->barY = place[1];
            d->placed = TRUE;
        }
    }
    return( TRUE );
}

/* The bar goes with the object (code review 2026-12-12: freed, it left
 * a bar painting from freed data every two seconds). */
SOM_Scope void SOMLINK wplp_wpUnInitData( WPLaunchPad *somSelf )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    close_drawer( d );
    if( d->bar ) {
        HWND     client = WinWindowFromID( d->bar, FID_CLIENT );
        PUSEITEM u = client ? take_bar_use( client ) : NULL;
        if( u ) {
            _wpDeleteFromObjUseList( somSelf, u );
            _wpFreeMem( somSelf, (PBYTE)u );
        }
        if( client ) WinSetWindowPtr( client, QW_BAR_OBJ, NULL );
        WinDestroyWindow( d->bar );
        d->bar = NULLHANDLE;
    }
    WPLaunchPad_parent_WPAbstract_wpUnInitData( somSelf );
}

/* Its default view is the bar. */
SOM_Scope HWND SOMLINK wplp_wpOpen( WPLaunchPad *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    if( ulView == OPEN_DEFAULT || ulView == OPEN_CONTENTS ) return( open_bar( somSelf ) );
    return( WPLaunchPad_parent_WPAbstract_wpOpen( somSelf, hwndCnr, ulView, param ) );
}

/* Any stored object but itself may be dropped on it: a button for it. */
SOM_Scope MRESULT SOMLINK wplp_wpDragOver( WPLaunchPad *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    USHORT i, n;
    (void)hwndCnr;
    if( !pdrgInfo || !( n = (USHORT)DrgQueryDragitemCount( pdrgInfo ) ) ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    for( i = 0; i < n; i++ ) {
        BOOL      awoken;
        WPObject *obj = wrp_wps_drag_object( pdrgInfo, DrgQueryDragitemPtr( pdrgInfo, i ), &awoken );
        BOOL      no = !obj || obj == (WPObject *)somSelf || !_wpQueryHandle( obj );
        if( obj && awoken ) _wpUnlockObject( obj );
        if( no ) return( MRFROM2SHORT( DOR_NODROP, DO_LINK ) );
    }
    return( MRFROM2SHORT( DOR_DROP, DO_LINK ) );
}

SOM_Scope MRESULT SOMLINK wplp_wpDrop( WPLaunchPad *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    BOOL      awoken, ok;
    WPObject *obj = wrp_wps_drag_object( pdrgInfo, pdrgItem, &awoken );
    (void)hwndCnr;
    if( !obj ) return( (MRESULT)RC_DROP_ERROR );
    ok = _wpAddToLaunchPad( somSelf, obj );
    if( awoken ) _wpUnlockObject( obj );
    return( (MRESULT)( ok ? RC_DROP_ITEMCOMPLETE : RC_DROP_ERROR ) );
}

/* Its default view is the bar (OPEN_CONTENTS), not the Settings notebook
 * an abstract object opens by default. */
SOM_Scope ULONG SOMLINK wplpM_wpclsQueryDefaultView( M_WPLaunchPad *somSelf )
{
    (void)somSelf;
    return( OPEN_CONTENTS );
}

SOM_Scope HPOINTER SOMLINK wplpM_wpclsQueryIcon( M_WPLaunchPad *somSelf )
{
    (void)somSelf;
    /* Breeze's quick-launch panel: a small bar of program buttons, as the
     * LaunchPad is (its menu icon, three bars, said nothing of that). */
    return( wrp_wps_library_icon( "org.kde.plasma.quicklaunch", SPTR_PROGRAM ) );
}

SOM_Scope PSZ SOMLINK wplpM_wpclsQueryTitle( M_WPLaunchPad *somSelf )
{
    (void)somSelf;
    return( "LaunchPad" );
}
