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
#define BAR_CLASS      "WrpLaunchPadBar"
#define QW_BAR_OBJ     0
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
 * the first whose title starts with the object's title. */
static HSWITCH running_entry( WPObject *obj )
{
    HAB      hab = WinQueryAnchorBlock( HWND_DESKTOP );
    PSWBLOCK sw;
    ULONG    n, size, i;
    HSWITCH  found = NULLHANDLE;
    PSZ      title;
    size_t   len;
    if( !_somIsA( obj, _WPProgram ) || !( title = _wpQueryTitle( obj ) ) || !( len = strlen( title ) ) ) return( NULLHANDLE );
    n = WinQuerySwitchList( hab, NULL, 0 );
    size = sizeof( SWBLOCK ) + n * sizeof( SWENTRY );
    if( !n || !( sw = (PSWBLOCK)malloc( size ) ) ) return( NULLHANDLE );
    n = WinQuerySwitchList( hab, sw, size );
    for( i = 0; i < n && !found; i++ ) {
        if( strnicmp( sw->aswentry[i].swctl.szSwtitle, title, len ) == 0 ) found = sw->aswentry[i].hswitch;
    }
    free( sw );
    return( found );
}

static void bar_size( WPLaunchPadData *d, LONG *cx, LONG *cy )
{
    *cx = GRIP_CX + (LONG)( d->count ? d->count : 1 ) * BUTTON_CX;
    *cy = BUTTON_CY;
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

static MRESULT EXPENTRY bar_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPLaunchPad     *lp = (WPLaunchPad *)WinQueryWindowPtr( hwnd, QW_BAR_OBJ );
    WPLaunchPadData *d = lp ? WPLaunchPadGetData( lp ) : NULL;
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        ULONG i;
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
            if( !obj ) continue;
            WinDrawPointer( hps, at + ICON_AT, ICON_AT + 2, _wpQueryIcon( obj ), DP_NORMAL );
            if( running_entry( obj ) ) {
                /* Running: a bar under the icon. */
                RECTL m = { at + ICON_AT + 8, 1, at + ICON_AT + 24, 4 };
                WinFillRect( hps, &m, SYSCLR_BUTTONDARK );
            }
            _wpUnlockObject( obj );
        }
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_BUTTON1DOWN:
        /* The grip: the bar follows the pointer until the button is let go. */
        if( button_at( SHORT1FROMMP( mp1 ) ) == NO_BUTTON && WinSetCapture( HWND_DESKTOP, hwnd ) ) {
            dragged = hwnd;
            WinQueryPointerPos( HWND_DESKTOP, &drag_from );
            WinQueryWindowPos( WinQueryWindow( hwnd, QW_PARENT ), &drag_start );
            return( (MRESULT)TRUE );
        }
        break;
    case WM_MOUSEMOVE:
        if( dragged == hwnd ) {
            POINTL p;
            WinQueryPointerPos( HWND_DESKTOP, &p );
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
            WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "~Remove from LaunchPad" ) );
        }
        /* With no title bar, the bar is closed from here. */
        mi.id = MID_CLOSE;
        WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "~Close" ) );
        /* The button's object, by handle: the buttons may change while the
         * menu is open (code review 2026-12-12). */
        WinSetWindowULong( hwnd, sizeof( PVOID ), i < d->count ? d->handles[i] : 0 );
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
        if( SHORT1FROMMP( mp1 ) == TID_REFRESH ) { WinInvalidateRect( hwnd, NULL, FALSE ); return( 0 ); }
        break;
    case DM_DRAGOVER:
        return( lp ? _wpDragOver( lp, NULLHANDLE, (PDRAGINFO)mp1 ) : MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    case DM_DROP: {
        PDRAGINFO di = (PDRAGINFO)mp1;
        USHORT    i, n;
        if( !lp || !DrgAccessDraginfo( di ) ) return( 0 );
        n = (USHORT)DrgQueryDragitemCount( di );
        for( i = 0; i < n; i++ ) _wpDrop( lp, NULLHANDLE, di, DrgQueryDragitemPtr( di, i ) );
        DrgFreeDraginfo( di );
        return( 0 );
    }
    case WM_DESTROY:
        if( dragged == hwnd ) {
            dragged = NULLHANDLE;
            WinSetCapture( HWND_DESKTOP, NULLHANDLE );
        }
        if( d ) d->bar = NULLHANDLE;
        break;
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
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), BAR_CLASS, bar_proc, CS_SIZEREDRAW, sizeof( PVOID ) + sizeof( ULONG ) );
    if( !( d->bar = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, BAR_CLASS, _wpQueryTitle( lp ), 0, NULLHANDLE, 0, &client ) ) )
        return( NULLHANDLE );
    WinSetWindowPtr( client, QW_BAR_OBJ, lp );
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
    d->handles[d->count++] = h;
    _wpSaveDeferred( somSelf );
    fit_bar( somSelf );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wplp_wpRemoveFromLaunchPad( WPLaunchPad *somSelf, ULONG ulIndex )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    if( ulIndex >= d->count ) return( FALSE );
    memmove( &d->handles[ulIndex], &d->handles[ulIndex + 1], ( d->count - ulIndex - 1 ) * sizeof( d->handles[0] ) );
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

/* OBJECTS=<ID>,<ID>,… (object IDs or hex handles): the buttons. */
SOM_Scope BOOL SOMLINK wplp_wpSetup( WPLaunchPad *somSelf, PSZ pszSetupString )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    char             v[1024], *p, *next;
    ULONG            cb = sizeof( v );
    if( !WPLaunchPad_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( !_wpScanSetupString( somSelf, pszSetupString, "OBJECTS", v, &cb ) ) return( TRUE );
    d->count = 0;
    for( p = v; p && *p && d->count < MAX_BUTTONS; p = next ) {
        HOBJECT h;
        if( ( next = strchr( p, ',' ) ) ) *next++ = '\0';
        h = *p == '<' ? WinQueryObject( p ) : (HOBJECT)strtoul( p, NULL, 16 );
        if( h ) d->handles[d->count++] = h;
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
    return( _wpSaveData( somSelf, LP_CLASS, LP_KEY_HANDLES, (PBYTE)d->handles, d->count * sizeof( d->handles[0] ) )
            || d->count == 0 );
}

SOM_Scope BOOL SOMLINK wplp_wpRestoreState( WPLaunchPad *somSelf, ULONG ulReserved )
{
    WPLaunchPadData *d = WPLaunchPadGetData( somSelf );
    ULONG            cb = sizeof( d->handles );
    if( !WPLaunchPad_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreData( somSelf, LP_CLASS, LP_KEY_HANDLES, (PBYTE)d->handles, &cb ) ) d->count = cb / sizeof( d->handles[0] );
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
    if( d->bar ) {
        HWND client = WinWindowFromID( d->bar, FID_CLIENT );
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
    return( (MRESULT)( ok ? RC_DROP_DROPCOMPLETE : RC_DROP_ERROR ) );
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
