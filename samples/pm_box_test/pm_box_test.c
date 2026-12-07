/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_box_test.c - GpiBox's rounded corners (the PM Reference: lHRound and
 * lVRound are the full axes of the ellipse that rounds each corner;
 * either 0, no rounding), drawn into a memory presentation space's
 * bitmap and read back with GpiQueryPel.
 *
 * Each check prints "pm_box_test: <name>: ok" or ": FAIL ...", then
 * "pm_box_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define BMP_CX 120
#define BMP_CY 80

static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_box_test: %s: ok\n", name ); }
    else printf( "pm_box_test: %s: FAIL got %ld want %ld\n", name, got, want );
}

static LONG pel( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x; pt.y = y;
    return( GpiQueryPel( hps, &pt ) );
}

static void box( HPS hps, LONG control, LONG x0, LONG y0, LONG x1, LONG y1, LONG h, LONG v, LONG *rc )
{
    POINTL pt;
    pt.x = x0; pt.y = y0;
    GpiMove( hps, &pt );
    pt.x = x1; pt.y = y1;
    *rc = GpiBox( hps, control, &pt, h, v );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    SIZEL sizl = { 0, 0 };
    HDC   hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    HPS   hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    BITMAPINFOHEADER2 bmih;
    HBITMAP hbm;
    LONG    rc;
    POINTL  pos;

    memset( &bmih, 0, sizeof( bmih ) );
    bmih.cbFix = sizeof( bmih );
    bmih.cx = BMP_CX;
    bmih.cy = BMP_CY;
    bmih.cPlanes = 1;
    bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    check( "a memory bitmap", hps != NULLHANDLE && hbm != NULLHANDLE && GpiSetBitmap( hps, hbm ) != HBM_ERROR, TRUE );
    GpiSetColor( hps, CLR_WHITE );
    box( hps, DRO_FILL, 0, 0, BMP_CX - 1, BMP_CY - 1, 0, 0, &rc );
    GpiSetColor( hps, CLR_RED );
    box( hps, DRO_FILL, 10, 10, 70, 50, 20, 20, &rc );
    check( "GpiBox with rounding", rc, GPI_OK );
    check( "the corner is rounded off", pel( hps, 10, 10 ) != CLR_RED, TRUE );
    check( "the opposite corner too", pel( hps, 70, 50 ) != CLR_RED, TRUE );
    check( "a side's middle is drawn", pel( hps, 40, 10 ), CLR_RED );
    check( "the inside is filled", pel( hps, 40, 30 ), CLR_RED );
    GpiQueryCurrentPosition( hps, &pos );
    check( "the current position stays", pos.x == 10 && pos.y == 10, TRUE );
    box( hps, DRO_FILL, 80, 10, 110, 50, 20, 0, &rc );
    check( "one axis 0: square corners", pel( hps, 80, 10 ), CLR_RED );
    box( hps, DRO_FILL, 80, 10, 110, 50, -1, 20, &rc );
    check( "a negative rounding refused", rc, GPI_ERROR );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_box_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
