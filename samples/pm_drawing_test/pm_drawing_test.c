/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_drawing_test.c - the drawing model of the GPI (the PM Reference) on a
 * memory bitmap: what is drawn is read back with GpiQueryPel.
 *
 *   - every kind of primitive has its own colours and mixes: GpiSetColor
 *     and its like set them all, GpiSetAttrs those of one, and the single
 *     queries tell the character's; the values that stand for the defaults.
 *
 * Each check prints "pm_drawing_test: <name>: ok" or ": FAIL ...", then
 * "pm_drawing_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_ERRORS
#define INCL_GPIERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define WIDTH  100
#define HEIGHT 100

static HAB hab;
static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_drawing_test: %s: ok\n", name ); }
    else printf( "pm_drawing_test: %s: FAIL got %ld want %ld\n", name, got, want );
}

/* The error the call before left. */
static LONG error( void )
{
    return( ERRORIDERROR( WinGetLastError( hab ) ) );
}

static LONG pel_at( HPS hps, LONG x, LONG y )
{
    POINTL p;
    p.x = x; p.y = y;
    return( GpiQueryPel( hps, &p ) );
}

static void box( HPS hps, LONG control, LONG x1, LONG y1, LONG x2, LONG y2 )
{
    POINTL p;
    p.x = x1; p.y = y1;
    GpiMove( hps, &p );
    p.x = x2; p.y = y2;
    GpiBox( hps, control, &p, 0, 0 );
}

static void attribute_checks( HPS hps )
{
    AREABUNDLE ab;
    LINEBUNDLE lb;

    check( "a new space: the default colour", GpiQueryColor( hps ), CLR_DEFAULT );
    check( "... and mix", GpiQueryMix( hps ), FM_DEFAULT );
    GpiSetColor( hps, CLR_RED );
    ab.lColor = CLR_BLUE;
    check( "GpiSetAttrs(PRIM_AREA)", GpiSetAttrs( hps, PRIM_AREA, ABB_COLOR, 0, &ab ), TRUE );
    check( "GpiQueryColor tells the character's", GpiQueryColor( hps ), CLR_RED );
    box( hps, DRO_OUTLINEFILL, 10, 10, 20, 20 );
    check( "the inside in the area's colour", pel_at( hps, 15, 15 ), CLR_BLUE );
    check( "the outline in the line's", pel_at( hps, 10, 15 ), CLR_RED );
    GpiSetColor( hps, CLR_GREEN );
    box( hps, DRO_OUTLINEFILL, 10, 10, 20, 20 );
    check( "GpiSetColor sets them all", pel_at( hps, 15, 15 ), CLR_GREEN );
    lb.usType = LINETYPE_DEFAULT;
    check( "a bundle takes no value for the default",
           GpiSetAttrs( hps, PRIM_LINE, LBB_TYPE, 0, &lb ), FALSE );
    check( "... PMERR_INV_LINE_TYPE_ATTR", error(), PMERR_INV_LINE_TYPE_ATTR );
    check( "a negative colour that is none", GpiSetColor( hps, -100 ), FALSE );
    check( "... PMERR_INV_COLOR_ATTR", error(), PMERR_INV_COLOR_ATTR );
    check( "the colour stays", GpiQueryColor( hps ), CLR_GREEN );
    GpiSetColor( hps, CLR_DEFAULT );
}

int main( void )
{
    HMQ     hmq;
    SIZEL   sizl;
    HDC     hdc;
    HPS     hps;
    HBITMAP hbm;
    BITMAPINFOHEADER2 bmp;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    sizl.cx = WIDTH; sizl.cy = HEIGHT;
    hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_NORMAL | GPIA_ASSOC );
    memset( &bmp, 0, sizeof( bmp ) );
    bmp.cbFix = 16;
    bmp.cx = WIDTH; bmp.cy = HEIGHT;
    bmp.cPlanes = 1; bmp.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmp, 0L, NULL, NULL );
    check( "a bitmap to draw in", hbm != NULLHANDLE && GpiSetBitmap( hps, hbm ) != HBM_ERROR, TRUE );
    GpiErase( hps );

    attribute_checks( hps );

    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_drawing_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
