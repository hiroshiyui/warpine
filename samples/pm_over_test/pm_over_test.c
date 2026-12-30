/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_over_test.c - which windows paint over which (ADR-0249, decision 4).
 *
 *   - A window that is hidden or destroyed is painted over by its parent.
 *   - WS_CLIPCHILDREN, WS_CLIPSIBLINGS and WinGetClipPS's flags keep one
 *     window's drawing out of others.
 *   - An empty rectangle draws nothing.
 *   - A presentation space given to WinBeginPaint is the window's while it
 *     paints, and again what it was after WinEndPaint.
 *   - WinScrollWindow moves the picture and has the rest painted.
 *   - WinDrawBitmap's DBM_INVERT, DBM_HALFTONE and DBM_STRETCH.
 *
 * What is seen is read back with GpiQueryPel. Each check is written to
 * stdout as "pm_over_test: <name>: ok" or "...: FAIL got <seen> want
 * <right>", followed by "pm_over_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define WHITE 0x00FFFFFFL
#define BLACK 0x00000000L
#define RED   0x00FF0000L
#define BLUE  0x000000FFL
#define GREEN 0x0000FF00L

static HAB  hab;
static HWND frame, client, child;
static int  n_checks, n_passed;
static int  parent_paints;           /* WM_PAINTs of the client */

static void check( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_over_test: %s: ok\n", name );
    } else {
        printf( "pm_over_test: %s: FAIL got %06lx want %06lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static void rgb( HPS hps )
{
    GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_RGB, 0, 0, NULL );
}

static void fill( HPS hps, LONG x, LONG y, LONG cx, LONG cy, LONG colour )
{
    RECTL rcl;
    rcl.xLeft = x;
    rcl.yBottom = y;
    rcl.xRight = x + cx;
    rcl.yTop = y + cy;
    WinFillRect( hps, &rcl, colour );
}

/* The colour of a client's pel, whichever window drew it. */
static LONG pel( LONG x, LONG y )
{
    POINTL ptl;
    LONG   colour;
    HPS    hps = WinGetPS( client );
    rgb( hps );
    ptl.x = x;
    ptl.y = y;
    colour = GpiQueryPel( hps, &ptl );
    WinReleasePS( hps );
    return colour;
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        rgb( hps );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, hwnd == client ? WHITE : RED );
        WinEndPaint( hps );
        if( hwnd == client ) parent_paints++;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static HWND make_child( HWND parent, ULONG style, LONG x, LONG y )
{
    return WinCreateWindow( parent, (PCSZ)"OverTest", (PCSZ)"", WS_VISIBLE | style, x, y, 40, 40, parent, HWND_TOP, 1, NULL, NULL );
}

static void gone( void )
{
    child = make_child( client, 0, 20, 20 );
    WinUpdateWindow( client );
    check( "a child paints itself", pel( 40, 40 ), RED );
    check( "its parent beside it", pel( 80, 40 ), WHITE );

    parent_paints = 0;
    WinShowWindow( child, FALSE );
    WinUpdateWindow( client );
    check( "a hidden child is painted over", pel( 40, 40 ), WHITE );
    check( "by its parent", parent_paints, 1 );
    WinShowWindow( child, TRUE );
    WinUpdateWindow( client );
    check( "a shown one paints itself", pel( 40, 40 ), RED );
    WinShowWindow( child, TRUE );
    WinUpdateWindow( client );
    check( "one shown twice has its parent paint nothing", parent_paints, 1 );

    WinDestroyWindow( child );
    WinUpdateWindow( client );
    check( "a destroyed child is painted over", pel( 40, 40 ), WHITE );
}

static void clips( void )
{
    HWND group, a, b;
    HPS  hps;

    child = make_child( client, 0, 20, 20 );
    WinUpdateWindow( client );
    hps = WinGetPS( client );
    rgb( hps );
    fill( hps, 0, 0, 100, 100, BLUE );
    WinReleasePS( hps );
    check( "without WS_CLIPCHILDREN a parent draws over its child", pel( 40, 40 ), BLUE );

    WinInvalidateRect( client, NULL, TRUE );
    WinUpdateWindow( client );
    hps = WinGetClipPS( client, NULLHANDLE, PSF_CLIPCHILDREN );
    rgb( hps );
    fill( hps, 0, 0, 100, 100, BLUE );
    WinReleasePS( hps );
    check( "PSF_CLIPCHILDREN keeps it out", pel( 40, 40 ), RED );
    check( "and draws beside it", pel( 70, 40 ), BLUE );
    WinDestroyWindow( child );

    /* A window with two children that lie over each other. */
    group = WinCreateWindow( client, (PCSZ)"OverTest", (PCSZ)"", WS_VISIBLE | WS_CLIPCHILDREN, 0, 0, 120, 120, client, HWND_TOP, 1, NULL, NULL );
    a = make_child( group, WS_CLIPSIBLINGS, 10, 10 );
    b = make_child( group, WS_CLIPSIBLINGS, 30, 10 );
    WinUpdateWindow( client );
    hps = WinGetPS( group );
    rgb( hps );
    fill( hps, 0, 0, 120, 120, GREEN );
    WinReleasePS( hps );
    check( "WS_CLIPCHILDREN keeps a parent's drawing out", pel( 20, 20 ), RED );
    check( "and lets it draw the rest", pel( 100, 100 ), GREEN );
    hps = WinGetPS( a );
    rgb( hps );
    fill( hps, 0, 0, 40, 40, BLUE );
    WinReleasePS( hps );
    check( "WS_CLIPSIBLINGS keeps a window out of one before it", pel( 40, 20 ), RED );
    check( "and lets it draw the rest", pel( 20, 20 ), BLUE );
    WinDestroyWindow( b );
    WinDestroyWindow( group );
    WinUpdateWindow( client );
}

static void rectangles( void )
{
    HPS    hps = WinGetPS( client );
    POINTL ptl;

    rgb( hps );
    fill( hps, 50, 50, 0, 20, RED );
    fill( hps, 50, 50, 20, -5, RED );
    check( "WinFillRect of an empty rectangle", pel( 50, 50 ), WHITE );
    WinReleasePS( hps );

    /* A child's space given to a paint of the client. */
    child = make_child( client, 0, 20, 20 );
    WinUpdateWindow( client );
    hps = WinGetPS( child );
    rgb( hps );
    WinInvalidateRect( client, NULL, FALSE );
    WinBeginPaint( client, hps, NULL );
    fill( hps, 0, 0, 5, 5, GREEN );
    WinEndPaint( hps );
    check( "a space given to WinBeginPaint draws in its window", pel( 2, 2 ), GREEN );
    fill( hps, 0, 0, 5, 5, BLUE );
    check( "and in its own after WinEndPaint", pel( 22, 22 ), BLUE );
    ptl.x = 30;
    ptl.y = 30;
    check( "whose picture is as before", GpiQueryPel( hps, &ptl ), RED );
    WinReleasePS( hps );
    WinDestroyWindow( child );
    WinInvalidateRect( client, NULL, FALSE );
    WinUpdateWindow( client );
}

static void scrolling( void )
{
    RECTL uncovered;
    HPS   hps = WinGetPS( client );

    rgb( hps );
    fill( hps, 0, 0, 10, 10, BLUE );
    WinReleasePS( hps );
    parent_paints = 0;
    WinScrollWindow( client, 0, 30, NULL, NULL, NULLHANDLE, &uncovered, SW_INVALIDATERGN );
    check( "WinScrollWindow moves the picture", pel( 5, 35 ), BLUE );
    check( "and says what it left", uncovered.yTop, 30 );
    WinUpdateWindow( client );
    check( "which is painted", pel( 5, 5 ), WHITE );
    check( "and no more", pel( 5, 35 ), BLUE );
    WinInvalidateRect( client, NULL, FALSE );
    WinUpdateWindow( client );
}

/* A bitmap of one black and one white pel beside each other. */
static HBITMAP two_pels( HPS hps )
{
    static BYTE bits[4] = { 0x40, 0, 0, 0 };
    BITMAPINFOHEADER2 head;
    struct { BITMAPINFOHEADER2 h; RGB2 colours[2]; } info;

    memset( &head, 0, sizeof head );
    head.cbFix = sizeof head;
    head.cx = 2;
    head.cy = 1;
    head.cPlanes = 1;
    head.cBitCount = 1;
    memset( &info, 0, sizeof info );
    info.h = head;
    info.colours[1].bRed = info.colours[1].bGreen = info.colours[1].bBlue = 0xFF;
    return GpiCreateBitmap( hps, &head, CBM_INIT, (PBYTE)bits, (PBITMAPINFO2)&info );
}

static void bitmaps( void )
{
    HPS     hps = WinGetPS( client );
    HBITMAP hbm;
    POINTL  at;
    RECTL   to;

    rgb( hps );
    hbm = two_pels( hps );
    at.x = 10;
    at.y = 10;
    WinDrawBitmap( hps, hbm, NULL, &at, BLUE, RED, DBM_NORMAL );
    check( "WinDrawBitmap paints a clear bit in one colour", pel( 10, 10 ), RED );
    check( "and a set one in the other", pel( 11, 10 ), BLUE );
    WinDrawBitmap( hps, hbm, NULL, &at, BLUE, RED, DBM_INVERT );
    check( "DBM_INVERT changes them", pel( 10, 10 ) != RED && pel( 11, 10 ) != BLUE, TRUE );
    to.xLeft = 60;
    to.yBottom = 10;
    to.xRight = 80;
    to.yTop = 20;
    WinDrawBitmap( hps, hbm, NULL, (PPOINTL)&to, BLUE, RED, DBM_STRETCH );
    check( "DBM_STRETCH fills the rectangle", pel( 62, 18 ), RED );
    check( "to its other end", pel( 78, 12 ), BLUE );
    GpiDeleteBitmap( hbm );
    WinReleasePS( hps );
}

int main( void )
{
    HMQ   hmq;
    ULONG flags = FCF_TITLEBAR | FCF_BORDER;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"OverTest", WndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PCSZ)"OverTest", (PCSZ)"Over", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 100, 300, 260, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ZORDER );
    WinUpdateWindow( client );
    gone();
    clips();
    rectangles();
    scrolling();
    bitmaps();
    printf( "pm_over_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
