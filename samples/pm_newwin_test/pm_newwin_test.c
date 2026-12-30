/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_newwin_test.c - how windows are made and gone, and what a frame does
 * with its messages (ADR-0249, decision 4).
 *
 *   - WinCreateWindow: WM_CREATE, then WM_ADJUSTWINDOWPOS; the place among
 *     its siblings; a class nobody registered is an error.
 *   - WinCreateStdWindow: a frame of the class WC_FRAME, of no size and
 *     without a client unless they are asked for; one made invisible is
 *     active once it is shown.
 *   - A frame passes what it does not process to its client, and asks the
 *     client before it handles WM_UPDATEFRAME.
 *   - WM_ENABLE is sent on a change only; a disabled window loses the
 *     focus.
 *   - Owned windows are destroyed with their owner.
 *   - WinQueryWindow, WinQueryWindowPos and WinQueryWindowRect, the
 *     desktop's too.
 *
 * Each check is written to stdout as "pm_newwin_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_newwin_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_SHLERRORS
#define INCL_WINERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define MSG_OWN ( WM_USER + 7 )

static HAB  hab;
static int  n_checks, n_passed;
static char journal[512];
static HWND watched;                 /* writes its messages into the journal */
static int  client_updates;          /* the client's answer to WM_UPDATEFRAME */
static PFNWP old_frame;

static void check( const char *name, int ok, const char *got, const char *want )
{
    n_checks++;
    if( ok ) {
        n_passed++;
        printf( "pm_newwin_test: %s: ok\n", name );
    } else {
        printf( "pm_newwin_test: %s: FAIL got %s want %s\n", name, got, want );
    }
    fflush( stdout );
}

static void equal( const char *name, ULONG got, ULONG want )
{
    char a[16], b[16];
    sprintf( a, "%lx", (unsigned long)got );
    sprintf( b, "%lx", (unsigned long)want );
    check( name, got == want, a, b );
}

/* The journal since the last check is `want`. */
static void told( const char *name, const char *want )
{
    check( name, strcmp( journal, want ) == 0, journal, want );
    journal[0] = '\0';
}

static void note( const char *what )
{
    if( strlen( journal ) + strlen( what ) + 2 < sizeof( journal ) ) {
        if( journal[0] != '\0' ) strcat( journal, " " );
        strcat( journal, what );
    }
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    char line[80];

    switch( msg ) {
    case WM_CREATE:
        note( "create" );
        break;
    case WM_ADJUSTWINDOWPOS: {
        PSWP swp = (PSWP)PVOIDFROMMP( mp1 );
        sprintf( line, "adjust(%lx,%ld,%ld,%ld,%ld)", (unsigned long)swp->fl, (long)swp->x, (long)swp->y, (long)swp->cx, (long)swp->cy );
        note( line );
        if( swp->cx == 77 ) {        /* chooses its own width */
            swp->cx = 70;
            return MRFROMSHORT( AWP_MINIMIZED );
        }
        break;
    }
    case WM_SIZE:
        sprintf( line, "size(%dx%d,%dx%d)", SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ), SHORT1FROMMP( mp2 ) != 0, SHORT2FROMMP( mp2 ) != 0 );
        if( hwnd == watched || watched == NULLHANDLE ) note( line );
        break;
    case WM_ENABLE:
        if( hwnd == watched ) note( SHORT1FROMMP( mp1 ) ? "enabled" : "disabled" );
        break;
    case WM_DESTROY:
        if( watched != NULLHANDLE ) note( "destroy" );
        break;
    case WM_UPDATEFRAME:
        if( hwnd == watched ) note( "client:update" );
        return MRFROMLONG( client_updates );
    case MSG_OWN:
        sprintf( line, "own(%lx,%lx)", (unsigned long)LONGFROMMP( mp1 ), (unsigned long)LONGFROMMP( mp2 ) );
        note( line );
        return MRFROMLONG( 0x5151 );
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* A frame's subclass, which hands everything on. */
static MRESULT EXPENTRY SubProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == MSG_OWN ) note( "frame" );
    if( msg == WM_FLASHWINDOW ) note( SHORT1FROMMP( mp1 ) ? "flash" : "steady" );
    return old_frame( hwnd, msg, mp1, mp2 );
}

static ULONG last_error( void ) { return ERRORIDERROR( WinGetLastError( hab ) ); }

static HWND child( HWND parent, HWND behind, ULONG id, LONG cx )
{
    return WinCreateWindow( parent, (PCSZ)"NewWin", (PCSZ)"", WS_VISIBLE, 5, 6, cx, 20, NULLHANDLE, behind, id, NULL, NULL );
}

static void made( HWND client )
{
    HWND a, b, c;
    SWP  swp;

    journal[0] = '\0';
    a = child( client, HWND_TOP, 1, 30 );
    told( "WM_CREATE, then WM_ADJUSTWINDOWPOS", "create adjust(3,5,6,30,20)" );
    b = child( client, HWND_TOP, 2, 77 );
    WinQueryWindowPos( b, &swp );
    equal( "which changes the place it is made at", swp.cx, 70 );
    c = child( client, a, 3, 30 );
    equal( "HWND_TOP puts it before the others", WinQueryWindow( client, QW_TOP ) == b, TRUE );
    equal( "a sibling, behind that one", WinQueryWindow( a, QW_NEXT ) == c, TRUE );
    WinQueryWindowPos( c, &swp );
    equal( "WinQueryWindowPos names the window before it", swp.hwndInsertBehind == a, TRUE );
    WinQueryWindowPos( b, &swp );
    equal( "or HWND_TOP", swp.hwndInsertBehind == HWND_TOP, TRUE );
    WinDestroyWindow( c );
    c = child( client, HWND_BOTTOM, 3, 30 );
    equal( "HWND_BOTTOM, behind all", WinQueryWindow( client, QW_BOTTOM ) == c, TRUE );
    equal( "a window elsewhere is no place", child( client, client, 4, 30 ), NULLHANDLE );
    equal( "its error", last_error(), PMERR_INVALID_HWND );
    equal( "a class nobody registered", WinCreateWindow( client, (PCSZ)"NoSuchClass", (PCSZ)"", 0, 0, 0, 9, 9, NULLHANDLE, HWND_TOP, 5, NULL, NULL ), NULLHANDLE );
    equal( "its error", last_error(), PMERR_INVALID_PARM );
    WinDestroyWindow( a );
    WinDestroyWindow( b );
    WinDestroyWindow( c );
}

static void standard( void )
{
    ULONG fcf = FCF_TITLEBAR | FCF_BORDER, placed = FCF_TITLEBAR | FCF_BORDER | FCF_SHELLPOSITION;
    HWND  frame, client = (HWND)1, before = WinQueryActiveWindow( HWND_DESKTOP );
    char  name[32];
    SWP   swp;

    journal[0] = '\0';
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, NULL, (PCSZ)"Bare", 0, NULLHANDLE, 7, &client );
    equal( "no class: a frame", WinIsWindow( hab, frame ), TRUE );
    equal( "without a client", client == NULLHANDLE && WinWindowFromID( frame, FID_CLIENT ) == NULLHANDLE, TRUE );
    WinQueryClassName( frame, sizeof( name ), (PSZ)name );
    check( "of the class WC_FRAME", strcmp( name, "#1" ) == 0, name, "#1" );
    equal( "it is not seen, and not active", WinQueryActiveWindow( HWND_DESKTOP ) == before, TRUE );
    WinSetWindowPos( frame, HWND_TOP, 300, 300, 100, 80, SWP_SIZE | SWP_MOVE );
    WinShowWindow( frame, TRUE );
    equal( "shown first, it is active", WinQueryActiveWindow( HWND_DESKTOP ) == frame, TRUE );
    WinDestroyWindow( frame );

    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, WC_LISTBOX, (PCSZ)"List", 0, NULLHANDLE, 8, &client );
    equal( "a client of a class of PM's", client != NULLHANDLE, TRUE );
    WinSendMsg( client, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "one" ) );
    equal( "which works", (ULONG)LONGFROMMR( WinSendMsg( client, LM_QUERYITEMCOUNT, 0, 0 ) ), 1 );
    WinDestroyWindow( frame );

    client = (HWND)1;
    equal( "a class nobody registered: no frame",
           WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"NoSuchClass", (PCSZ)"No", 0, NULLHANDLE, 9, &client ), NULLHANDLE );
    equal( "its error", last_error(), PMERR_ATOM_NAME_NOT_FOUND );

    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"NewWin", (PCSZ)"Nowhere", 0, NULLHANDLE, 9, &client );
    told( "without FCF_SHELLPOSITION, its client is only made", "create" );
    WinQueryWindowPos( frame, &swp );
    equal( "and it has no size", swp.cx * 10000 + swp.cy, 0 );
    WinDestroyWindow( frame );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &placed, (PCSZ)"NewWin", (PCSZ)"Placed", 0, NULLHANDLE, 9, &client );
    check( "with it, its client hears WM_SIZE too", strncmp( journal, "create size(0x0,1x1)", 20 ) == 0, journal, "create size(0x0,1x1)" );
    WinDestroyWindow( frame );
}

static void controls_by_data( void )
{
    FRAMECDATA data;
    HWND       frame;

    memset( &data, 0, sizeof( data ) );
    data.cb = sizeof( data );
    data.flCreateFlags = FCF_TITLEBAR | FCF_SYSMENU;
    frame = WinCreateWindow( HWND_DESKTOP, WC_FRAME, (PCSZ)"Data", 0, 300, 300, 100, 80, NULLHANDLE, HWND_TOP, 10, &data, NULL );
    equal( "WC_FRAME with FRAMECDATA has the controls it names",
           WinWindowFromID( frame, FID_TITLEBAR ) != NULLHANDLE && WinWindowFromID( frame, FID_SYSMENU ) != NULLHANDLE, TRUE );
    equal( "and no other", WinWindowFromID( frame, FID_MINMAX ), NULLHANDLE );
    WinDestroyWindow( frame );
}

static void messages( HWND frame, HWND client )
{
    ULONG  info;
    POINTL size;

    journal[0] = '\0';
    equal( "a frame's client answers", (ULONG)LONGFROMMR( WinSendMsg( frame, MSG_OWN, MPFROMLONG( 1 ), MPFROMLONG( 2 ) ) ), 0x5151 );
    told( "what the frame does not process", "own(1,2)" );
    old_frame = WinSubclassWindow( frame, SubProc );
    equal( "and through a subclass", (ULONG)LONGFROMMR( WinSendMsg( frame, MSG_OWN, MPFROMLONG( 3 ), MPFROMLONG( 4 ) ) ), 0x5151 );
    told( "which sees it first", "frame own(3,4)" );
    WinFlashWindow( frame, TRUE );
    WinFlashWindow( frame, FALSE );
    told( "WinFlashWindow sends WM_FLASHWINDOW", "flash steady" );
    WinSubclassWindow( frame, old_frame );

    watched = client;
    client_updates = FALSE;
    equal( "WM_UPDATEFRAME: handled", (ULONG)LONGFROMMR( WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_TITLEBAR ), 0 ) ), TRUE );
    told( "after the client was asked", "client:update" );
    client_updates = TRUE;
    equal( "the client did it", (ULONG)LONGFROMMR( WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_TITLEBAR ), 0 ) ), TRUE );
    journal[0] = '\0';
    client_updates = FALSE;
    watched = NULLHANDLE;

    info = (ULONG)LONGFROMMR( WinSendMsg( frame, WM_QUERYFRAMEINFO, 0, 0 ) );
    equal( "WM_QUERYFRAMEINFO: a frame that may be active", info, FI_FRAME | FI_ACTIVATEOK );
    info = (ULONG)LONGFROMMR( WinSendMsg( client, WM_QUERYFRAMEINFO, 0, 0 ) );
    equal( "its client is no frame", info, 0 );
    size.x = size.y = -1;
    WinSendMsg( frame, WM_QUERYBORDERSIZE, MPFROMP( &size ), 0 );
    equal( "WM_QUERYBORDERSIZE: the sizing border's", (ULONG)size.x * 100 + (ULONG)size.y,
           (ULONG)WinQuerySysValue( HWND_DESKTOP, SV_CXSIZEBORDER ) * 100 + (ULONG)WinQuerySysValue( HWND_DESKTOP, SV_CYSIZEBORDER ) );
}

static void enabled( HWND client )
{
    HWND kid = child( client, HWND_TOP, 1, 30 );

    WinSetFocus( HWND_DESKTOP, kid );
    watched = kid;
    journal[0] = '\0';
    WinEnableWindow( kid, TRUE );
    told( "enabling an enabled window tells nothing", "" );
    WinEnableWindow( kid, FALSE );
    told( "WM_ENABLE comes before the call returns", "disabled" );
    equal( "a disabled window loses the focus", WinQueryFocus( HWND_DESKTOP ) == kid, FALSE );
    WinEnableWindow( kid, TRUE );
    told( "and when it is enabled", "enabled" );
    watched = NULLHANDLE;
    WinDestroyWindow( kid );
}

static void owned( HWND frame, HWND client )
{
    ULONG fcf = FCF_TITLEBAR | FCF_BORDER;
    HWND  kid = child( client, HWND_TOP, 1, 30 ), box, other;

    box = WinCreateWindow( client, (PCSZ)"NewWin", (PCSZ)"", 0, 0, 0, 9, 9, kid, HWND_TOP, 2, NULL, NULL );
    other = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, NULL, (PCSZ)"Owned", 0, NULLHANDLE, 3, NULL );
    WinSetOwner( other, kid );
    equal( "QW_FRAMEOWNER: the owner's frame", WinQueryWindow( other, QW_FRAMEOWNER ) == frame, TRUE );
    equal( "QW_NEXTTOP: after a frame, the one it owns", WinQueryWindow( frame, QW_NEXTTOP ) == other, TRUE );
    equal( "QW_PREVTOP: and back", WinQueryWindow( other, QW_PREVTOP ) == frame, TRUE );
    WinDestroyWindow( kid );
    equal( "a window goes with its owner", WinIsWindow( hab, box ), FALSE );
    equal( "a frame, too", WinIsWindow( hab, other ), FALSE );
    equal( "the owner's own frame stays", WinIsWindow( hab, frame ), TRUE );
}

static void desktop( void )
{
    RECTL rcl;
    SWP   swp;
    ULONG want = (ULONG)WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ) * 0x10000 + (ULONG)WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN );

    WinQueryWindowRect( HWND_DESKTOP, &rcl );
    equal( "the desktop is as large as the screen", (ULONG)rcl.xRight * 0x10000 + (ULONG)rcl.yTop, want );
    WinQueryWindowPos( HWND_DESKTOP, &swp );
    equal( "by its place, too", (ULONG)swp.cx * 0x10000 + (ULONG)swp.cy, want );
}

int main( void )
{
    HMQ   hmq;
    HWND  frame, client;
    ULONG fcf = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"NewWin", WndProc, 0, 4 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"NewWin", (PCSZ)"New windows", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 50, 50, 400, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );

    made( client );
    standard();
    controls_by_data();
    WinSetActiveWindow( HWND_DESKTOP, frame );
    messages( frame, client );
    enabled( client );
    owned( frame, client );
    desktop();

    printf( "pm_newwin_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
