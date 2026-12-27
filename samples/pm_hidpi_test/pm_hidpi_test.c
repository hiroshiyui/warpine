/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_hidpi_test.c - pictures at a display scale under Warpine (ADR-0159
 * step 5)
 *
 *   - an icon of a bitmap array (16, 32 and 64 pels, written by
 *     make_icons.py): WinLoadPointer shows the 32-pel picture, and
 *     WinDrawPointer's DP_MINI the 16-pel mini icon; at a display scale the
 *     64-pel entry is drawn in the 32-pel one's place (the golden pictures)
 *   - a memory presentation space's bitmap with text, blitted to the
 *     window as it is and stretched twice its size (GpiBitBlt with four
 *     points): the stretched pels are the source's, each twice; at a
 *     display scale both come from the bitmap's host pixels, as does a
 *     stretched part of a rectangle that begins outside the bitmap
 *
 * The checks run at scale 1 (pels); the window then stays, painted, for
 * the scripted golden pictures, until it is closed.
 *
 * Each check is written to stdout:
 *
 *   pm_hidpi_test: <name>: ok
 *   pm_hidpi_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_hidpi_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#include <os2.h>
#include <string.h>
#include "pm_hidpi_test.h"

/* <pmgpi.h>'s RGB colours, where the headers lack them (the SDK's). */
#ifndef RGB_WHITE
#define RGB_BLACK  0x00000000L
#define RGB_BLUE   0x000000FFL
#define RGB_GREEN  0x0000FF00L
#define RGB_RED    0x00FF0000L
#define RGB_WHITE  0x00FFFFFFL
#endif
#define BMP_CX     64
#define BMP_CY     24
#define OUTSIDE    8      /* pels of a source past the bitmap's edges */

static HAB      hab;
static HPOINTER sizes;
static HPS      mem_ps;            /* the memory PS with the text bitmap */
static int      n_checks = 0;
static int      n_passed = 0;

/* ---------- output (no libc printf) ---------- */

static char *append_str( char *p, const char *s )
{
    while( *s ) *p++ = *s++;
    *p = '\0';
    return p;
}

static char *append_long( char *p, LONG n )
{
    char  tmp[12];
    int   i = 0;
    ULONG u = n < 0 ? (ULONG)-n : (ULONG)n;
    if( n < 0 ) *p++ = '-';
    do { tmp[i++] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    while( i ) *p++ = tmp[--i];
    *p = '\0';
    return p;
}

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, LONG got, LONG want )
{
    char  line[160];
    char *p = append_str( line, "pm_hidpi_test: " );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        p = append_long( p, want );
        append_str( p, "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* ---------- drawing ---------- */

static void fill( HPS hps, LONG l, LONG b, LONG r, LONG t, LONG rgb )
{
    RECTL rc;
    WinSetRect( hab, &rc, l, b, r, t );
    WinFillRect( hps, &rc, rgb );
}

static LONG pel( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x; pt.y = y;
    return GpiQueryPel( hps, &pt );
}

/* A memory PS in RGB mode with a cx x cy bitmap selected. */
static HPS memory_ps( LONG cx, LONG cy )
{
    SIZEL             size;
    BITMAPINFOHEADER2 bmih;
    HDC               hdc;
    HPS               hps;
    HBITMAP           hbm;

    size.cx = cx; size.cy = cy;
    hdc = DevOpenDC( hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &size, PU_PELS | GPIA_ASSOC | GPIT_MICRO );
    memset( &bmih, 0, sizeof bmih );
    bmih.cbFix = sizeof bmih; bmih.cx = cx; bmih.cy = cy; bmih.cPlanes = 1; bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    return hps;
}

/* The text bitmap: black "Warp" on white, and a one-pel black column at
 * x = 60 for the stretch check. */
static void draw_text_bitmap( HPS hps )
{
    POINTL pt;
    fill( hps, 0, 0, BMP_CX, BMP_CY, RGB_WHITE );
    GpiSetColor( hps, RGB_BLACK );
    pt.x = 2; pt.y = 6;
    GpiCharStringAt( hps, &pt, 4, "Warp" );
    fill( hps, 60, 0, 61, BMP_CY, RGB_BLACK );
}

/* The scene of the golden pictures: the icon, its mini icon, the bitmap
 * as it is and stretched twice its size. */
static void paint_scene( HPS hps )
{
    POINTL pts[4];
    fill( hps, 0, 0, 400, 200, RGB_WHITE );
    WinDrawPointer( hps, 10, 140, sizes, DP_NORMAL );
    WinDrawPointer( hps, 60, 140, sizes, DP_MINI );
    pts[0].x = 10; pts[0].y = 100; pts[1].x = 10 + BMP_CX; pts[1].y = 100 + BMP_CY;
    pts[2].x = 0; pts[2].y = 0;
    GpiBitBlt( hps, mem_ps, 3, pts, ROP_SRCCOPY, BBO_IGNORE );
    pts[0].x = 10; pts[0].y = 20; pts[1].x = 10 + 2 * BMP_CX; pts[1].y = 20 + 2 * BMP_CY;
    pts[2].x = 0; pts[2].y = 0; pts[3].x = BMP_CX; pts[3].y = BMP_CY;
    GpiBitBlt( hps, mem_ps, 4, pts, ROP_SRCCOPY, BBO_IGNORE );
    /* From beyond the bitmap's left and lower edges, half as large again:
     * what is on the bitmap, as sharp as the others. */
    pts[0].x = 180; pts[0].y = 20;
    pts[1].x = 180 + 3 * ( BMP_CX + OUTSIDE ) / 2; pts[1].y = 20 + 3 * ( BMP_CY + OUTSIDE ) / 2;
    pts[2].x = -OUTSIDE; pts[2].y = -OUTSIDE; pts[3].x = BMP_CX; pts[3].y = BMP_CY;
    GpiBitBlt( hps, mem_ps, 4, pts, ROP_SRCCOPY, BBO_IGNORE );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
        paint_scene( hps );
        WinEndPaint( hps );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* ---------- checks ---------- */

static void icon_checks( void )
{
    HPS ps = memory_ps( 40, 40 );

    check( "WinLoadPointer of a bitmap array", sizes != NULLHANDLE, TRUE );
    fill( ps, 0, 0, 40, 40, RGB_WHITE );
    check( "WinDrawPointer", WinDrawPointer( ps, 0, 0, sizes, DP_NORMAL ), TRUE );
    check( "the 32-pel picture is shown: red inside", pel( ps, 16, 16 ), RGB_RED );
    check( "... its green border", pel( ps, 0, 0 ), RGB_GREEN );
    check( "... no diagonal (that is the 64-pel entry's)", pel( ps, 10, 10 ), RGB_RED );
    check( "... 32 pels wide", pel( ps, 31, 31 ) == RGB_GREEN && pel( ps, 32, 32 ) == RGB_WHITE, TRUE );
    fill( ps, 0, 0, 40, 40, RGB_WHITE );
    check( "WinDrawPointer DP_MINI", WinDrawPointer( ps, 0, 0, sizes, DP_MINI ), TRUE );
    check( "DP_MINI draws the 16-pel mini icon: blue", pel( ps, 8, 8 ), RGB_BLUE );
    check( "... 16 pels wide", pel( ps, 15, 15 ) == RGB_BLUE && pel( ps, 16, 16 ) == RGB_WHITE, TRUE );
}

static void blit_checks( HWND client )
{
    HPS    hps = WinGetPS( client );
    POINTL pts[4];

    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    fill( hps, 0, 0, 200, 80, RGB_WHITE );
    pts[0].x = 0; pts[0].y = 0; pts[1].x = 2 * BMP_CX; pts[1].y = 2 * BMP_CY;
    pts[2].x = 0; pts[2].y = 0; pts[3].x = BMP_CX; pts[3].y = BMP_CY;
    check( "GpiBitBlt stretched from a memory bitmap",
           GpiBitBlt( hps, mem_ps, 4, pts, ROP_SRCCOPY, BBO_IGNORE ), GPI_OK );
    check( "the source's black column, twice as wide",
           pel( hps, 120, 5 ) == RGB_BLACK && pel( hps, 121, 5 ) == RGB_BLACK, TRUE );
    check( "... and white beside it", pel( hps, 119, 5 ) == RGB_WHITE && pel( hps, 122, 5 ) == RGB_WHITE, TRUE );
    /* From 8 pels left of and below the bitmap: its column comes at
     * 2 * (60 + 8), and what is not on the bitmap is not drawn. */
    fill( hps, 0, 0, 200, 80, RGB_RED );
    pts[1].x = 2 * ( BMP_CX + OUTSIDE ); pts[1].y = 2 * ( BMP_CY + OUTSIDE );
    pts[2].x = -OUTSIDE; pts[2].y = -OUTSIDE;
    check( "GpiBitBlt stretched from beyond the bitmap's edge",
           GpiBitBlt( hps, mem_ps, 4, pts, ROP_SRCCOPY, BBO_IGNORE ), GPI_OK );
    check( "... the column where the whole rectangle puts it",
           pel( hps, 135, 20 ) == RGB_WHITE && pel( hps, 136, 20 ) == RGB_BLACK &&
           pel( hps, 137, 20 ) == RGB_BLACK && pel( hps, 138, 20 ) == RGB_WHITE, TRUE );
    check( "... nothing outside the bitmap", pel( hps, 15, 20 ) == RGB_RED && pel( hps, 20, 15 ) == RGB_RED, TRUE );
    WinReleasePS( hps );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    HWND  frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    sizes = WinLoadPointer( HWND_DESKTOP, NULLHANDLE, ID_ICON_SIZES );
    mem_ps = memory_ps( BMP_CX, BMP_CY );
    draw_text_bitmap( mem_ps );
    WinRegisterClass( hab, "HiDpiTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "HiDpiTest", "Pictures at a scale",
                                0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 300, 300, 260, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );

    icon_checks();
    blit_checks( client );
    WinInvalidateRect( client, NULL, FALSE );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyPointer( sizes );
    append_str( append_long( append_str( append_long( append_str( line, "pm_hidpi_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
