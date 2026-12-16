/*
 * vio_ps_test.c - advanced VIO (round eight C9): VIO presentation spaces
 * of a PM program (VioCreatePS, VioDestroyPS), the VIO calls on one by its
 * handle, one associated with a window's device context (VioAssociate)
 * and drawn into it, its origin (VioSetOrg / VioGetOrg), VioShowPS and
 * the cell size (VioGetDeviceCellSize).
 *
 * Each check prints "vio_ps_test: <name>: ok" or ": FAIL ...", then
 * "vio_ps_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_VIO
#define INCL_AVIO
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define CX 320
#define CY 200
/* The CGA palette's red, green and blue (attribute colours 4, 2, 1). */
#define CGA_RED   0xAA0000L
#define CGA_GREEN 0x00AA00L
#define CGA_BLUE  0x0000AAL

static int passed, total;

static void check( const char *name, long got, long want )
{
    total++;
    if( got == want ) {
        passed++;
        printf( "vio_ps_test: %s: ok\n", name );
    } else {
        printf( "vio_ps_test: %s: FAIL (got %ld, want %ld)\n", name, got, want );
    }
}

/* The client's pel at (x, y), as RGB. */
static long pel( HWND hwnd, LONG x, LONG y )
{
    HPS    hps = WinGetPS( hwnd );
    POINTL pt;
    long   rgb;

    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    pt.x = x; pt.y = y;
    rgb = GpiQueryPel( hps, &pt );
    WinReleasePS( hps );
    return( rgb );
}

int main( void )
{
    HAB    hab = WinInitialize( 0 );
    HMQ    hmq = WinCreateMsgQueue( hab, 0 );
    ULONG  fl = FCF_TITLEBAR | FCF_SIZEBORDER;
    HWND   hwndClient;
    HWND   frame;
    HDC    hdc;
    HVPS   hvps = 0, hvps2 = 0, bad = 0;
    BYTE   cells[ 4 ];
    USHORT cb, row, col;
    SHORT  h, w, r, c;
    BYTE   red = 0x40, green = 0x20;
    BYTE   blank[ 2 ] = { ' ', 0x40 };

    WinRegisterClass( hab, "VioPsTest", WinDefWindowProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fl, "VioPsTest", "vio_ps_test",
                                0, NULLHANDLE, 0, &hwndClient );
    WinSetWindowPos( frame, HWND_TOP, 20, 20, CX, CY, SWP_SIZE | SWP_MOVE | SWP_SHOW );

    check( "VioCreatePS", VioCreatePS( &hvps, 25, 80, 0, 1, 0 ), 0 );
    check( "a handle", hvps != 0, 1 );
    check( "a second space", VioCreatePS( &hvps2, 10, 40, 0, 1, 0 ) == 0 && hvps2 != hvps, 1 );
    check( "another format refused", VioCreatePS( &bad, 25, 80, 2, 1, 0 ), 421 );
    check( "no rows refused", VioCreatePS( &bad, 0, 80, 0, 1, 0 ), 421 );
    check( "a reserved handle refused", VioCreatePS( &bad, 25, 80, 0, 1, 1 ), 421 );
    check( "VioGetDeviceCellSize", VioGetDeviceCellSize( &h, &w, hvps ) == 0 && h == 16 && w == 8, 1 );
    check( "VioGetDeviceCellSize of no space", VioGetDeviceCellSize( &h, &w, 0 ), 436 );

    /* The calls write and read the space their handle names. */
    VioWrtCharStrAtt( "Hello", 5, 0, 0, &green, hvps );
    cb = sizeof( cells );
    check( "VioReadCellStr of the space", VioReadCellStr( cells, &cb, 0, 0, hvps ) == 0
           && cb == 4 && cells[ 0 ] == 'H' && cells[ 1 ] == 0x20 && cells[ 2 ] == 'e', 1 );
    cb = sizeof( cells );
    VioReadCellStr( cells, &cb, 0, 0, hvps2 );
    check( "the other space untouched", cells[ 0 ] == ' ' && cells[ 1 ] == 0x07, 1 );
    check( "a row past the space refused", VioWrtCharStrAtt( "x", 1, 10, 0, &red, hvps2 ), 358 );
    VioWrtTTY( "ab\r\nc", 5, hvps2 );
    check( "VioWrtTTY moves the space's cursor", VioGetCurPos( &row, &col, hvps2 ) == 0 && row == 1 && col == 1, 1 );

    /* Associated with the client's device context, it is drawn there. */
    hdc = WinOpenWindowDC( hwndClient );
    check( "VioAssociate", VioAssociate( hdc, hvps ), 0 );
    check( "associated twice refused", VioAssociate( hdc, hvps ), 499 );
    check( "a second space on the same DC refused", VioAssociate( hdc, hvps2 ), 499 );
    check( "a DC that is no window's refused", VioAssociate( 12345, hvps2 ), 421 );
    {
        RECTL rcl;
        WinQueryWindowRect( hwndClient, &rcl );
        VioWrtNCell( blank, 1, 0, 0, hvps );
        check( "a write is drawn at the top-left", pel( hwndClient, 2, rcl.yTop - 3 ), CGA_RED );
        VioWrtNAttr( &green, 1, 0, 0, hvps );
        check( "drawn again in its new colour", pel( hwndClient, 2, rcl.yTop - 3 ), CGA_GREEN );
        check( "the blank after the text in black", pel( hwndClient, 8 * 5 + 2, rcl.yTop - 3 ), 0 );
        /* The origin: row 1 at the top. */
        blank[ 1 ] = 0x10;
        VioWrtNCell( blank, 1, 1, 0, hvps );
        check( "VioSetOrg", VioSetOrg( 1, 0, hvps ), 0 );
        check( "VioGetOrg", VioGetOrg( &r, &c, hvps ) == 0 && r == 1 && c == 0, 1 );
        check( "the origin's row at the top", pel( hwndClient, 2, rcl.yTop - 3 ), CGA_BLUE );
        check( "an origin past the space refused", VioSetOrg( 25, 0, hvps ), 358 );
        check( "VioShowPS", VioShowPS( 25, 80, 0, hvps ), 0 );
        check( "VioShowPS past the space refused", VioShowPS( 1, 1, 2000, hvps ), 421 );
    }

    check( "VioDestroyPS while associated refused", VioDestroyPS( hvps ), 499 );
    check( "VioAssociate with no DC", VioAssociate( 0, hvps ), 0 );
    check( "VioDestroyPS", VioDestroyPS( hvps ), 0 );
    check( "a destroyed handle refused", VioDestroyPS( hvps ), 436 );
    check( "VioDestroyPS of the second", VioDestroyPS( hvps2 ), 0 );

    printf( "vio_ps_test: done %d/%d\n", passed, total );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
