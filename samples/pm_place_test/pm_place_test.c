/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_place_test.c - what windows are asked and told when they are placed
 * (ADR-0249, decision 4).
 *
 *   - WM_ADJUSTWINDOWPOS and WM_CALCVALIDRECTS before a window is moved or
 *     sized; WM_WINDOWPOSCHANGED, WM_SIZE, WM_SHOW and WM_MOVE before the
 *     call returns.
 *   - What the answer to WM_CALCVALIDRECTS keeps of the picture.
 *   - Owned frames move with their owner.
 *   - WM_VRNDISABLED and WM_VRNENABLED when what of a window is to be seen
 *     changes, for one that asked (WinSetVisibleRegionNotify).
 *
 * Every window writes what it gets into one log, which is compared with
 * what the messages' pages say. Each check is written to stdout as
 * "pm_place_test: <name>: ok" or "...: FAIL got <log> want <log>",
 * followed by "pm_place_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define WHITE 0x00FFFFFFL
#define RED   0x00FF0000L
#define BLUE  0x000000FFL

static HAB   hab;
static HWND  frame, client, kid, kid2, deep;
static PFNWP old_frame;
static int   n_checks, n_passed;
static int   answer_width;           /* the kid's WM_ADJUSTWINDOWPOS sets it */
static LONG  answer_valid;           /* its WM_CALCVALIDRECTS; -1: the default */
static char  journal[1024];

static void check( const char *name, int ok, const char *got, const char *want )
{
    n_checks++;
    if( ok ) {
        n_passed++;
        printf( "pm_place_test: %s: ok\n", name );
    } else {
        printf( "pm_place_test: %s: FAIL got %s want %s\n", name, got, want );
    }
    fflush( stdout );
}

/* The log since the last check is `want`. */
static void told( const char *name, const char *want )
{
    check( name, strcmp( journal, want ) == 0, journal, want );
    journal[0] = '\0';
}

static void equal( const char *name, LONG got, LONG want )
{
    char a[16], b[16];
    sprintf( a, "%lx", (unsigned long)got );
    sprintf( b, "%lx", (unsigned long)want );
    check( name, got == want, a, b );
}

static void note( const char *what )
{
    if( strlen( journal ) + strlen( what ) + 2 < sizeof( journal ) ) {
        if( journal[0] != '\0' ) strcat( journal, " " );
        strcat( journal, what );
    }
}

static const char *name_of( HWND hwnd )
{
    return hwnd == frame ? "frame" : hwnd == client ? "client" : hwnd == kid ? "kid" : hwnd == kid2 ? "kid2" : hwnd == deep ? "deep" : NULL;
}

/* One of the messages about places, written down. */
static void journal_msg( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    char        line[120];
    const char *who = name_of( hwnd );
    PSWP        swp;
    PRECTL      rcl;

    if( who == NULL ) return;
    switch( msg ) {
    case WM_ADJUSTWINDOWPOS:
        swp = (PSWP)PVOIDFROMMP( mp1 );
        sprintf( line, "%s:adjust(%ld,%ld,%ld,%ld)", who, (long)swp->x, (long)swp->y, (long)swp->cx, (long)swp->cy );
        break;
    case WM_CALCVALIDRECTS:
        rcl = (PRECTL)PVOIDFROMMP( mp1 );
        sprintf( line, "%s:valid(%ldx%ld,%ldx%ld)", who, (long)( rcl[0].xRight - rcl[0].xLeft ),
                 (long)( rcl[0].yTop - rcl[0].yBottom ), (long)( rcl[1].xRight - rcl[1].xLeft ),
                 (long)( rcl[1].yTop - rcl[1].yBottom ) );
        break;
    case WM_WINDOWPOSCHANGED:
        swp = (PSWP)PVOIDFROMMP( mp1 );
        sprintf( line, "%s:changed(%lx,%lx)", who, (unsigned long)swp->fl, (unsigned long)LONGFROMMP( mp2 ) );
        break;
    case WM_SIZE:
        sprintf( line, "%s:size(%dx%d,%dx%d)", who, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ), SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ) );
        break;
    case WM_SHOW:
        sprintf( line, "%s:show(%d)", who, SHORT1FROMMP( mp1 ) );
        break;
    case WM_MOVE:
        sprintf( line, "%s:move", who );
        break;
    case WM_VRNDISABLED:
        sprintf( line, "%s:stop", who );
        break;
    case WM_VRNENABLED:
        sprintf( line, "%s:go(%ld)", who, (long)LONGFROMMP( mp1 ) );
        break;
    default:
        return;
    }
    note( line );
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    journal_msg( hwnd, msg, mp1, mp2 );
    if( msg == WM_PAINT ) {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_RGB, 0, 0, NULL );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, hwnd == client ? WHITE : RED );
        WinEndPaint( hps );
        return 0;
    }
    if( hwnd == kid && msg == WM_ADJUSTWINDOWPOS && answer_width != 0 ) {
        ( (PSWP)PVOIDFROMMP( mp1 ) )->cx = answer_width;
        return MRFROMLONG( 0 );
    }
    if( hwnd == kid && msg == WM_CALCVALIDRECTS && answer_valid >= 0 ) return MRFROMLONG( answer_valid );
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY FrameProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    journal_msg( hwnd, msg, mp1, mp2 );
    return old_frame( hwnd, msg, mp1, mp2 );
}

static HWND make( HWND parent, const char *cls, LONG x, LONG y, ULONG id )
{
    return WinCreateWindow( parent, (PCSZ)cls, (PCSZ)"", WS_VISIBLE, x, y, 40, 40, parent, HWND_TOP, id, NULL, NULL );
}

static void asked_and_told( void )
{
    SWP swp;

    WinSetWindowPos( kid, NULLHANDLE, 20, 30, 50, 60, SWP_SIZE | SWP_MOVE );
    told( "a window moved and sized is asked, then told",
          "kid:adjust(20,30,50,60) kid:valid(40x40,50x60) kid:changed(3,0) kid:size(40x40,50x60) kid:move" );
    WinSetWindowPos( kid, NULLHANDLE, 10, 30, 0, 0, SWP_MOVE );
    told( "one only moved is not sized", "kid:adjust(10,30,0,0) kid:changed(2,0) kid:move" );
    WinSetWindowPos( kid, NULLHANDLE, 0, 0, 40, 40, SWP_SIZE | SWP_NOADJUST );
    told( "SWP_NOADJUST: it is not asked where", "kid:valid(50x60,40x40) kid:changed(1,0) kid:size(50x60,40x40)" );
    answer_width = 55;
    WinSetWindowPos( kid, NULLHANDLE, 0, 0, 70, 40, SWP_SIZE );
    answer_width = 0;
    told( "what it writes into the SWP counts",
          "kid:adjust(0,0,70,40) kid:valid(40x40,55x40) kid:changed(1,0) kid:size(40x40,55x40)" );
    WinQueryWindowPos( kid, &swp );
    equal( "and is where it goes", swp.cx, 55 );
    WinSetWindowPos( kid, NULLHANDLE, 0, 0, 0, 0, SWP_HIDE );
    told( "a window hidden", "kid:changed(10,0) kid:show(0)" );
    WinShowWindow( kid, TRUE );
    told( "and shown", "kid:changed(8,0) kid:show(1)" );
    WinShowWindow( kid, TRUE );
    told( "twice: nothing to tell", "" );
    WinSetWindowPos( kid2, NULLHANDLE, 110, 10, 0, 0, SWP_MOVE );
    told( "its children with CS_MOVENOTIFY hear that it moved",
          "kid2:adjust(110,10,0,0) kid2:changed(2,0) kid2:move deep:move" );
}

static void many( void )
{
    SWP swp[2];

    memset( swp, 0, sizeof( swp ) );
    swp[0].hwnd = kid;
    swp[0].fl = SWP_SIZE | SWP_MOVE;
    swp[0].x = 10;
    swp[0].y = 10;
    swp[0].cx = swp[0].cy = 40;
    swp[1] = swp[0];
    swp[1].hwnd = kid2;
    swp[1].x = 100;
    swp[1].cx = 45;
    equal( "WinSetMultWindowPos", WinSetMultWindowPos( hab, swp, 2 ), TRUE );
    told( "asks all, then places them, then tells",
          "kid:adjust(10,10,40,40) kid2:adjust(100,10,45,40) kid:valid(55x40,40x40) kid2:valid(40x40,45x40)"
          " kid:changed(3,0) kid:size(55x40,40x40) kid2:changed(3,0) kid2:size(40x40,45x40) kid:move kid2:move deep:move" );
}

/* The colour of a pel of the kid. */
static LONG pel( LONG x, LONG y )
{
    POINTL ptl;
    LONG   colour;
    HPS    hps = WinGetPS( kid );
    GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_RGB, 0, 0, NULL );
    ptl.x = x;
    ptl.y = y;
    colour = GpiQueryPel( hps, &ptl );
    WinReleasePS( hps );
    return colour;
}

/* The kid is 40 by 40, red, with a blue mark in its bottom-left corner;
 * then it is made 60 by 60 with `answer`. */
static void enlarge( LONG answer )
{
    RECTL rcl;
    HPS   hps;

    WinSetWindowPos( kid, NULLHANDLE, 0, 0, 40, 40, SWP_SIZE );
    WinInvalidateRect( kid, NULL, FALSE );
    WinUpdateWindow( client );
    hps = WinGetPS( kid );
    GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_RGB, 0, 0, NULL );
    rcl.xLeft = rcl.yBottom = 0;
    rcl.xRight = rcl.yTop = 10;
    WinFillRect( hps, &rcl, BLUE );
    WinReleasePS( hps );
    answer_valid = answer;
    WinSetWindowPos( kid, NULLHANDLE, 0, 0, 60, 60, SWP_SIZE );
    answer_valid = -1;
    WinUpdateWindow( kid );
}

static void pictures( void )
{
    enlarge( -1 );
    equal( "the default keeps the picture at the top left", pel( 5, 25 ), BLUE );
    equal( "and what is new is painted", pel( 5, 5 ), RED );
    enlarge( CVR_ALIGNLEFT | CVR_ALIGNBOTTOM );
    equal( "CVR_ALIGNBOTTOM keeps it at the bottom", pel( 5, 5 ), BLUE );
    equal( "and paints above it", pel( 5, 50 ), RED );
    enlarge( CVR_ALIGNRIGHT | CVR_ALIGNTOP );
    equal( "CVR_ALIGNRIGHT keeps it at the right", pel( 25, 25 ), BLUE );
    equal( "and paints beside it", pel( 5, 25 ), RED );
    WinSetWindowPos( kid, NULLHANDLE, 30, 20, 0, 0, SWP_MOVE );
    equal( "a window moved takes its picture along", pel( 25, 25 ), BLUE );
    WinUpdateWindow( client );
    equal( "and paints none of it", pel( 25, 25 ), BLUE );
    WinSetWindowPos( kid, NULLHANDLE, 10, 10, 0, 0, SWP_MOVE );
    WinSetWindowPos( kid, NULLHANDLE, 30, 20, 0, 0, SWP_MOVE );
    WinUpdateWindow( client );
    equal( "one placed over what waits to be painted is painted after it", pel( 45, 5 ), RED );
    WinSetWindowPos( kid, NULLHANDLE, 10, 10, 0, 0, SWP_MOVE );
    enlarge( CVR_REDRAW );
    equal( "CVR_REDRAW keeps nothing", pel( 5, 25 ), RED );
    equal( "at the bottom either", pel( 5, 5 ), RED );
    journal[0] = '\0';
}

static void frames( void )
{
    WinSetWindowPos( frame, NULLHANDLE, 60, 60, 0, 0, SWP_MOVE );
    told( "a frame moved: only who has CS_MOVENOTIFY hears it", "kid2:move deep:move" );
    WinShowWindow( frame, FALSE );
    told( "a frame hidden tells its client", "client:show(0)" );
    WinShowWindow( frame, TRUE );
    told( "and shown", "client:show(1)" );

    old_frame = WinSubclassWindow( frame, FrameProc );
    WinSetWindowPos( frame, NULLHANDLE, 70, 60, 0, 0, SWP_MOVE );
    told( "a subclassed frame is asked and told itself", "frame:adjust(70,60,0,0) frame:changed(2,0) frame:move kid2:move deep:move" );
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_MAXIMIZE );
    check( "WM_WINDOWPOSCHANGED says AWP_MAXIMIZED", strstr( journal, "frame:changed(803,20000)" ) != NULL, journal, "frame:changed(803,20000)" );
    check( "the client's size went before the call returned", strstr( journal, "client:size(" ) != NULL, journal, "client:size" );
    journal[0] = '\0';
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE );
    check( "and AWP_RESTORED", strstr( journal, "frame:changed(1003,40000)" ) != NULL, journal, "frame:changed(1003,40000)" );
    journal[0] = '\0';
    WinSubclassWindow( frame, old_frame );
}

static HWND owned_frame( ULONG fcf )
{
    HWND own_client;
    HWND own = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fcf, (PCSZ)"PlaceTest", (PCSZ)"Owned", 0, NULLHANDLE, 2, &own_client );
    WinSetOwner( own, frame );
    WinSetWindowPos( own, NULLHANDLE, 300, 100, 150, 100, SWP_SIZE | SWP_MOVE );
    return own;
}

static void owned( void )
{
    SWP  a, b;
    HWND with = owned_frame( FCF_TITLEBAR ), without = owned_frame( FCF_TITLEBAR | FCF_NOMOVEWITHOWNER );

    WinSetWindowPos( frame, NULLHANDLE, 85, 80, 0, 0, SWP_MOVE );
    WinQueryWindowPos( with, &a );
    WinQueryWindowPos( without, &b );
    equal( "an owned frame moves with its owner", a.x * 1000 + a.y, 315120 );
    equal( "one with FCF_NOMOVEWITHOWNER stays", b.x * 1000 + b.y, 300100 );
    WinDestroyWindow( with );
    WinDestroyWindow( without );
}

/* The bounds of the kid's visible region, as x0 y0 x1 y1, two digits each. */
static LONG seen( HPS hps, HRGN region, ULONG want )
{
    RECTL rcl;
    equal( "WinQueryVisibleRegion", WinQueryVisibleRegion( kid, region ), want );
    GpiQueryRegionBox( hps, region, &rcl );
    return ( ( rcl.xLeft * 100 + rcl.yBottom ) * 100 + rcl.xRight ) * 100 + rcl.yTop;
}

static void regions( void )
{
    HPS  hps = WinGetPS( client );
    HRGN region = GpiCreateRegion( hps, 0, NULL );

    WinSetWindowPos( kid, NULLHANDLE, 10, 10, 40, 40, SWP_SIZE | SWP_MOVE );
    equal( "all of the kid is to be seen", seen( hps, region, RGN_RECT ), 4040 );
    equal( "WinSetVisibleRegionNotify", WinSetVisibleRegionNotify( kid, TRUE ), TRUE );
    journal[0] = '\0';
    WinSetWindowPos( kid, NULLHANDLE, -15, -5, 0, 0, SWP_MOVE | SWP_NOADJUST );
    told( "a window moved partly out of its parent hears it", "kid:changed(2,0) kid:move kid:stop kid:go(1)" );
    equal( "what its parent leaves of it", seen( hps, region, RGN_RECT ), 15054040 );
    WinShowWindow( client, FALSE );
    told( "its parent was hidden", "client:changed(10,0) client:show(0) kid:stop kid:go(1)" );
    equal( "nothing of it is to be seen", seen( hps, region, RGN_NULL ), 0 );
    WinShowWindow( client, TRUE );
    told( "and shown", "client:changed(8,0) client:show(1) kid:stop kid:go(1)" );
    WinLockWindowUpdate( HWND_DESKTOP, client );
    told( "WinLockWindowUpdate", "kid:stop" );
    WinLockWindowUpdate( HWND_DESKTOP, NULLHANDLE );
    told( "and its end: nothing changed", "kid:go(0)" );
    WinSetVisibleRegionNotify( kid, FALSE );
    WinSetWindowPos( kid, NULLHANDLE, 10, 10, 0, 0, SWP_MOVE | SWP_NOADJUST );
    told( "one that no longer asks is not told", "kid:changed(2,0) kid:move" );
    GpiDestroyRegion( hps, region );
    WinReleasePS( hps );
}

int main( void )
{
    HMQ   hmq;
    ULONG fcf = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;

    answer_valid = -1;
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"PlaceTest", WndProc, 0, 0 );
    WinRegisterClass( hab, (PCSZ)"PlaceMove", WndProc, CS_MOVENOTIFY, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"PlaceTest", (PCSZ)"Placing", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 50, 50, 400, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );
    kid = make( client, "PlaceTest", 10, 10, 1 );
    kid2 = make( client, "PlaceMove", 100, 10, 2 );
    deep = make( kid2, "PlaceMove", 5, 5, 3 );
    WinUpdateWindow( frame );
    journal[0] = '\0';

    asked_and_told();
    many();
    pictures();
    frames();
    owned();
    regions();

    printf( "pm_place_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
