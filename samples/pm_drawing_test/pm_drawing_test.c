/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_drawing_test.c - the drawing model of the GPI (the PM Reference) on a
 * memory bitmap: what is drawn is read back with GpiQueryPel.
 *
 *   - every kind of primitive has its own colours and mixes: GpiSetColor
 *     and its like set them all, GpiSetAttrs those of one, and the single
 *     queries tell the character's; the values that stand for the defaults;
 *   - a segment keeps the calls made while it is open, and they are carried
 *     out when it is drawn: under the transforms of then, with their errors
 *     then; what a chained segment starts with.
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

static BOOL red( HPS hps, LONG x, LONG y )
{
    return( pel_at( hps, x, y ) == CLR_RED );
}

static BOOL move_model( HPS hps, LONG dx, LONG dy )
{
    MATRIXLF m;
    memset( &m, 0, sizeof( m ) );
    m.fxM11 = m.fxM22 = 0x10000;
    m.lM31 = dx; m.lM32 = dy; m.lM33 = 1;
    return( GpiSetModelTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE ) );
}

static void segment_checks( HPS hps )
{
    LONG  names[4];
    RECTL r;

    GpiErase( hps );
    GpiSetDrawingMode( hps, DM_RETAIN );
    check( "a segment", GpiOpenSegment( hps, 1 ), TRUE );
    GpiSetColor( hps, CLR_RED );
    box( hps, DRO_FILL, 0, 0, 9, 9 );
    GpiSetColor( hps, CLR_BLUE );
    check( "GpiSetDrawingMode in one", GpiSetDrawingMode( hps, DM_DRAW ), FALSE );
    check( "... PMERR_INV_IN_SEG", error(), PMERR_INV_IN_SEG );
    check( "drawn while it is open", GpiDrawChain( hps ), TRUE );
    check( "... in its colour", red( hps, 5, 5 ), TRUE );
    GpiCloseSegment( hps );
    move_model( hps, 40, 30 );
    check( "drawn again elsewhere", GpiDrawSegment( hps, 1 ), TRUE );
    check( "... and again", GpiDrawSegment( hps, 1 ), TRUE );
    /* GpiQueryPel takes world coordinates too. */
    move_model( hps, 0, 0 );
    check( "... by the transform of now", red( hps, 45, 35 ) && !red( hps, 85, 65 ), TRUE );

    /* Opened again: what comes goes before what is there. */
    GpiErase( hps );
    GpiOpenSegment( hps, 1 );
    GpiSetColor( hps, CLR_BLUE );
    box( hps, DRO_FILL, 5, 0, 19, 9 );
    GpiCloseSegment( hps );
    GpiDrawChain( hps );
    check( "put before what is there", red( hps, 7, 5 ) && pel_at( hps, 15, 5 ) == CLR_BLUE, TRUE );
    GpiSetDrawingMode( hps, DM_DRAWANDRETAIN );
    check( "opened again in DM_DRAWANDRETAIN", GpiOpenSegment( hps, 1 ), FALSE );
    check( "... PMERR_INV_MODE_FOR_REOPEN_SEG", error(), PMERR_INV_MODE_FOR_REOPEN_SEG );

    /* An area left open. */
    check( "drawn and kept", GpiOpenSegment( hps, 2 ) && GpiBeginArea( hps, BA_BOUNDARY ), TRUE );
    check( "closed in an area", GpiCloseSegment( hps ), TRUE );
    check( "... PMERR_AREA_INCOMPLETE", error(), PMERR_AREA_INCOMPLETE );
    check( "drawn with it", GpiDrawSegment( hps, 2 ), FALSE );
    check( "... PMERR_AREA_INCOMPLETE", error(), PMERR_AREA_INCOMPLETE );

    /* An error is that of the drawing. */
    GpiSetDrawingMode( hps, DM_RETAIN );
    GpiOpenSegment( hps, 3 );
    check( "GpiEndArea kept", GpiEndArea( hps ), GPI_OK );
    GpiCloseSegment( hps );
    check( "... drawn", GpiDrawSegment( hps, 3 ), FALSE );
    check( "... PMERR_NOT_IN_AREA", error(), PMERR_NOT_IN_AREA );

    check( "GpiQuerySegmentNames", GpiQuerySegmentNames( hps, 2, 9, 4, names ), 2 );
    check( "... in the order of the names", names[0] == 2 && names[1] == 3, TRUE );
    check( "GpiDeleteSegments", GpiDeleteSegments( hps, 1, 3 ), TRUE );
    check( "... all of them", GpiQuerySegmentNames( hps, 1, 9, 4, names ), 0 );
    check( "GpiDrawSegment of none", GpiDrawSegment( hps, 1 ), FALSE );
    check( "... PMERR_SEG_NOT_FOUND", error(), PMERR_SEG_NOT_FOUND );
    GpiSetDrawingMode( hps, DM_DRAW );

    /* Viewing limits the wrong way round clip everything. */
    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    r.xLeft = 1; r.xRight = 0; r.yBottom = 0; r.yTop = 99;
    check( "GpiSetViewingLimits to nothing", GpiSetViewingLimits( hps, &r ), TRUE );
    box( hps, DRO_FILL, 0, 0, 9, 9 );
    r.xLeft = 0; r.xRight = 99;
    GpiSetViewingLimits( hps, &r );
    check( "... draws nothing", red( hps, 0, 5 ) || red( hps, 1, 5 ), FALSE );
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
    segment_checks( hps );

    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_drawing_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
