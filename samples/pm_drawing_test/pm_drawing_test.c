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
 *     then; what a chained segment starts with;
 *   - preserved attributes and GpiPop; segments that call others, with their
 *     transforms and visibility; the chain's order; dynamic segments, draw
 *     controls and boundary data; a drawing stopped by another thread;
 *   - markers.
 *
 * Each check prints "pm_drawing_test: <name>: ok" or ": FAIL ...", then
 * "pm_drawing_test: done <passed>/<total>".
 */
#define INCL_DOSPROCESS
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_ERRORS
#define INCL_GPIERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* Open Watcom's headers lack the default set's symbols. */
#ifndef MARKSYM_DEFAULT
#define MARKSYM_DEFAULT     0
#define MARKSYM_SOLIDSQUARE 8
#endif

/* PMERR_* and others some of the headers this is built with lack. */
#ifndef PVIS_VISIBLE
#define PVIS_INVISIBLE 1
#define PVIS_VISIBLE   2
#endif
#ifndef RVIS_VISIBLE
#define RVIS_ERROR     0
#define RVIS_INVISIBLE 1
#define RVIS_PARTIAL   2
#define RVIS_VISIBLE   3
#endif
#ifndef HDC_ERROR
#define HDC_ERROR ((HDC)-1)
#endif

#define WIDTH  100
#define HEIGHT 100

static HAB hab;
static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_drawing_test: %s: ok\n", name ); }
    else printf( "pm_drawing_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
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
    check( "GpiEndArea without an area", GpiEndArea( hps ), GPI_ERROR );
    check( "... PMERR_NOT_IN_AREA", error(), PMERR_NOT_IN_AREA );
    check( "GpiStrokePath kept without a path", GpiStrokePath( hps, 1, 0 ), GPI_OK );
    GpiCloseSegment( hps );
    check( "... drawn", GpiDrawSegment( hps, 3 ), FALSE );
    check( "... PMERR_PATH_UNKNOWN", error(), PMERR_PATH_UNKNOWN );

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

static void matrix( MATRIXLF *m, LONG dx, LONG dy )
{
    memset( m, 0, sizeof( *m ) );
    m->fxM11 = m->fxM22 = 0x10000;
    m->lM31 = dx; m->lM32 = dy; m->lM33 = 1;
}

static LONG call( HPS hps, LONG segment, LONG dx, LONG dy )
{
    MATRIXLF m;
    matrix( &m, dx, dy );
    return( GpiCallSegmentMatrix( hps, segment, 9, &m, TRANSFORM_ADD ) );
}

/* An unchained segment with a box of 5 x 5 at the origin. */
static void unchained_box( HPS hps, LONG segment )
{
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_OFF );
    GpiOpenSegment( hps, segment );
    box( hps, DRO_FILL, 0, 0, 4, 4 );
    GpiCloseSegment( hps );
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_ON );
}

static void preserve_checks( HPS hps )
{
    POINTL     p, q;
    LINEBUNDLE lb;

    check( "the attribute mode at first", GpiQueryAttrMode( hps ), AM_NOPRESERVE );
    GpiSetColor( hps, CLR_RED );
    p.x = 3; p.y = 4;
    GpiMove( hps, &p );
    check( "AM_PRESERVE", GpiSetAttrMode( hps, AM_PRESERVE ) && GpiQueryAttrMode( hps ) == AM_PRESERVE, TRUE );
    GpiSetColor( hps, CLR_BLUE );
    p.x = 50;
    GpiSetCurrentPosition( hps, &p );
    check( "GpiPop of one", GpiPop( hps, 1 ), TRUE );
    GpiQueryCurrentPosition( hps, &q );
    check( "... the position back", q.x == 3 && q.y == 4 && GpiQueryColor( hps ) == CLR_BLUE, TRUE );
    check( "... more than there are", GpiPop( hps, 2 ), FALSE );
    check( "... PMERR_SEG_CALL_STACK_EMPTY", error(), PMERR_SEG_CALL_STACK_EMPTY );
    check( "... and the colour", GpiPop( hps, 1 ) && GpiQueryColor( hps ) == CLR_RED, TRUE );
    lb.lColor = CLR_GREEN; lb.usType = LINETYPE_DOT;
    GpiSetAttrs( hps, PRIM_LINE, LBB_COLOR | LBB_TYPE, 0, &lb );
    check( "GpiSetAttrs: one for each", GpiPop( hps, 1 ) && GpiQueryLineType( hps ) == LINETYPE_DEFAULT, TRUE );
    GpiQueryAttrs( hps, PRIM_LINE, LBB_COLOR, &lb );
    check( "... in the bundle's order", lb.lColor, CLR_GREEN );
    GpiPop( hps, 1 );
    GpiSetAttrMode( hps, AM_NOPRESERVE );
}

static void call_checks( HPS hps )
{
    MATRIXLF m;

    GpiErase( hps );
    GpiSetDrawingMode( hps, DM_RETAIN );
    unchained_box( hps, 10 );
    GpiOpenSegment( hps, 11 );
    GpiSetColor( hps, CLR_RED );
    check( "GpiCallSegmentMatrix kept", call( hps, 10, 20, 0 ), GPI_OK );
    call( hps, 10, 40, 0 );
    check( "... of the open segment", call( hps, 11, 0, 0 ), GPI_ERROR );
    check( "... PMERR_CALLED_SEG_IS_CURRENT", error(), PMERR_CALLED_SEG_IS_CURRENT );
    GpiCloseSegment( hps );
    check( "GpiDrawChain: called ones with it", GpiDrawChain( hps ), TRUE );
    check( "... each by its own transform", red( hps, 22, 2 ) && red( hps, 42, 2 ) && !red( hps, 62, 2 ), TRUE );
    check( "... and none alone", red( hps, 2, 2 ), FALSE );

    /* The segment's own transform. */
    GpiErase( hps );
    matrix( &m, 0, 50 );
    check( "GpiSetSegmentTransformMatrix", GpiSetSegmentTransformMatrix( hps, 11, 9, &m, TRANSFORM_REPLACE ), TRUE );
    check( "GpiQuerySegmentTransformMatrix",
           GpiQuerySegmentTransformMatrix( hps, 11, 9, &m ) && m.lM32 == 50 && m.fxM11 == 0x10000, TRUE );
    GpiDrawSegment( hps, 11 );
    check( "... applies to those it calls", red( hps, 22, 52 ) && !red( hps, 22, 2 ), TRUE );
    GpiSetSegmentTransformMatrix( hps, 11, 0, NULL, TRANSFORM_REPLACE );

    /* Visibility goes down. */
    GpiErase( hps );
    check( "GpiSetSegmentAttrs ATTR_VISIBLE off", GpiSetSegmentAttrs( hps, 11, ATTR_VISIBLE, ATTR_OFF ), TRUE );
    check( "GpiQuerySegmentAttrs", GpiQuerySegmentAttrs( hps, 11, ATTR_VISIBLE ), ATTR_OFF );
    GpiDrawChain( hps );
    check( "... hides those it calls", red( hps, 22, 2 ), FALSE );
    GpiSetSegmentAttrs( hps, 11, ATTR_PROP_VISIBLE, ATTR_OFF );
    GpiDrawChain( hps );
    check( "... unless they are asked themselves", red( hps, 22, 2 ), TRUE );
    check( "no such attribute", GpiQuerySegmentAttrs( hps, 11, 3 ), ATTR_ERROR );
    check( "... PMERR_INV_SEG_ATTR", error(), PMERR_INV_SEG_ATTR );

    /* A called segment gives the attributes back that it preserved. */
    GpiErase( hps );
    GpiDeleteSegments( hps, 1, 99 );
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_OFF );
    GpiOpenSegment( hps, 12 );
    GpiSetAttrMode( hps, AM_PRESERVE );
    GpiSetColor( hps, CLR_BLUE );
    GpiSetAttrMode( hps, AM_NOPRESERVE );
    box( hps, DRO_FILL, 0, 0, 4, 4 );
    call( hps, 13, 0, 0 );
    GpiCloseSegment( hps );
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_ON );
    GpiOpenSegment( hps, 14 );
    GpiSetColor( hps, CLR_RED );
    call( hps, 12, 0, 0 );
    box( hps, DRO_FILL, 10, 0, 14, 4 );
    GpiCloseSegment( hps );
    check( "a called one that is not there", GpiDrawChain( hps ), FALSE );
    check( "... PMERR_CALLED_SEG_NOT_FOUND", error(), PMERR_CALLED_SEG_NOT_FOUND );
    unchained_box( hps, 13 );
    GpiDrawChain( hps );
    check( "preserved in a called one", pel_at( hps, 2, 2 ) == CLR_BLUE && red( hps, 12, 2 ), TRUE );
    GpiOpenSegment( hps, 13 );
    call( hps, 12, 0, 0 );
    GpiCloseSegment( hps );
    check( "two that call each other", GpiDrawChain( hps ), FALSE );
    check( "... PMERR_SEG_CALL_RECURSIVE", error(), PMERR_SEG_CALL_RECURSIVE );
    GpiSetSegmentAttrs( hps, 13, ATTR_CHAINED, ATTR_ON );
    check( "a called one that is chained", GpiDrawChain( hps ), FALSE );
    check( "... PMERR_CALLED_SEG_IS_CHAINED", error(), PMERR_CALLED_SEG_IS_CHAINED );
    GpiDeleteSegments( hps, 1, 99 );
    GpiSetDrawingMode( hps, DM_DRAW );
}

static void segment_box( HPS hps, LONG segment, LONG color, LONG x )
{
    GpiOpenSegment( hps, segment );
    GpiSetColor( hps, color );
    box( hps, DRO_FILL, x, 0, x + 9, 9 );
    GpiCloseSegment( hps );
}

static void chain_checks( HPS hps )
{
    RECTL r;

    GpiErase( hps );
    GpiSetDrawingMode( hps, DM_RETAIN );
    segment_box( hps, 1, CLR_RED, 0 );
    segment_box( hps, 2, CLR_BLUE, 0 );
    segment_box( hps, 3, CLR_RED, 20 );
    check( "the chain's last", GpiQuerySegmentPriority( hps, 0, HIGHER_PRI ), 3 );
    check( "... and the one before", GpiQuerySegmentPriority( hps, 3, LOWER_PRI ), 2 );
    GpiDrawChain( hps );
    check( "later ones over earlier ones", pel_at( hps, 5, 5 ), CLR_BLUE );
    check( "GpiSetSegmentPriority", GpiSetSegmentPriority( hps, 1, 2, HIGHER_PRI ), TRUE );
    GpiErase( hps );
    check( "GpiDrawFrom", GpiDrawFrom( hps, 2, 1 ), TRUE );
    check( "... the section alone", red( hps, 5, 5 ) && !red( hps, 25, 5 ), TRUE );
    check( "... from none", GpiDrawFrom( hps, 9, 1 ), FALSE );
    check( "... PMERR_SEG_NOT_FOUND", error(), PMERR_SEG_NOT_FOUND );

    /* Draw controls and boundary data. */
    check( "DCTL_DISPLAY at first", GpiQueryDrawControl( hps, DCTL_DISPLAY ), DCTL_ON );
    GpiErase( hps );
    GpiSetDrawControl( hps, DCTL_DISPLAY, DCTL_OFF );
    check( "DCTL_BOUNDARY", GpiSetDrawControl( hps, DCTL_BOUNDARY, DCTL_ON ), TRUE );
    GpiDrawChain( hps );
    check( "nothing is displayed", red( hps, 25, 5 ), FALSE );
    check( "GpiQueryBoundaryData", GpiQueryBoundaryData( hps, &r ), TRUE );
    check( "... of what would be", r.xLeft == 0 && r.yBottom == 0 && r.xRight == 29 && r.yTop == 9, TRUE );
    GpiResetBoundaryData( hps );
    GpiQueryBoundaryData( hps, &r );
    check( "... null", r.xLeft > r.xRight, TRUE );
    GpiSetDrawControl( hps, DCTL_BOUNDARY, DCTL_OFF );
    GpiSetDrawControl( hps, DCTL_DISPLAY, DCTL_ON );
    GpiSetColor( hps, CLR_RED );
    box( hps, DRO_FILL, 60, 60, 69, 69 );
    GpiSetDrawControl( hps, DCTL_ERASE, DCTL_ON );
    GpiDrawChain( hps );
    check( "DCTL_ERASE", red( hps, 25, 5 ) && !red( hps, 65, 65 ), TRUE );
    GpiSetDrawControl( hps, DCTL_ERASE, DCTL_OFF );

    /* Dynamic segments, over the red of segment 3. */
    GpiSetInitialSegmentAttrs( hps, ATTR_DYNAMIC, ATTR_ON );
    segment_box( hps, 4, CLR_BLUE, 25 );
    GpiSetInitialSegmentAttrs( hps, ATTR_DYNAMIC, ATTR_OFF );
    GpiDrawChain( hps );
    check( "a dynamic one is not drawn with the chain", red( hps, 27, 5 ), TRUE );
    check( "GpiDrawDynamics", GpiDrawDynamics( hps ), TRUE );
    check( "... in exclusive-OR", pel_at( hps, 27, 5 ), CLR_PINK );
    check( "GpiRemoveDynamics", GpiRemoveDynamics( hps, 4, 4 ), TRUE );
    check( "... takes it away", red( hps, 27, 5 ), TRUE );
    GpiRemoveDynamics( hps, 4, 4 );
    check( "... once", red( hps, 27, 5 ), TRUE );
    GpiSetDrawControl( hps, DCTL_DYNAMIC, DCTL_ON );
    GpiDrawChain( hps );
    GpiDrawChain( hps );
    check( "DCTL_DYNAMIC: over the chain each time", pel_at( hps, 27, 5 ), CLR_PINK );
    GpiSetDrawControl( hps, DCTL_DYNAMIC, DCTL_OFF );
    GpiDeleteSegments( hps, 1, 99 );
    GpiSetDrawingMode( hps, DM_DRAW );
}

/* Whether any pel of a rectangle is red. */
static BOOL red_in( HPS hps, LONG x1, LONG y1, LONG x2, LONG y2 )
{
    LONG x, y;
    for( y = y1; y <= y2; y++ ) for( x = x1; x <= x2; x++ ) if( red( hps, x, y ) ) return( TRUE );
    return( FALSE );
}

static void marker_checks( HPS hps, HDC hdc )
{
    POINTL p, two[2];
    SIZEF  size;
    FATTRS fattrs;
    LONG   caps[2];

    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    check( "the marker at first", GpiQueryMarker( hps ), MARKSYM_DEFAULT );
    check( "... and its set", GpiQueryMarkerSet( hps ), LCID_DEFAULT );
    DevQueryCaps( hdc, CAPS_MARKER_HEIGHT, 2, caps );
    check( "GpiQueryMarkerBox: the device's",
           GpiQueryMarkerBox( hps, &size ) && size.cx == caps[1] << 16 && size.cy == caps[0] << 16, TRUE );
    p.x = 20; p.y = 20;
    check( "GpiMarker", GpiMarker( hps, &p ), GPI_OK );
    check( "... a cross", red( hps, 20, 20 ) && red( hps, 18, 18 ) && red( hps, 22, 18 ) && !red( hps, 20, 18 ), TRUE );
    GpiQueryCurrentPosition( hps, &p );
    check( "... the position on it", p.x == 20 && p.y == 20, TRUE );
    check( "GpiSetMarker", GpiSetMarker( hps, MARKSYM_SOLIDSQUARE ) && GpiQueryMarker( hps ) == MARKSYM_SOLIDSQUARE, TRUE );
    size.cx = MAKEFIXED( 21, 0 ); size.cy = MAKEFIXED( 11, 0 );
    check( "GpiSetMarkerBox", GpiSetMarkerBox( hps, &size ), TRUE );
    two[0].x = 50; two[0].y = 20; two[1].x = 50; two[1].y = 60;
    check( "GpiPolyMarker", GpiPolyMarker( hps, 2, two ), GPI_OK );
    check( "... each in the box", red( hps, 40, 15 ) && red( hps, 60, 65 ) && !red( hps, 61, 60 ) && !red( hps, 50, 66 ), TRUE );
    check( "a count below 0", GpiPolyMarker( hps, -1, two ), GPI_ERROR );
    check( "... PMERR_INV_LENGTH_OR_COUNT", error(), PMERR_INV_LENGTH_OR_COUNT );
    check( "a symbol past 255", GpiSetMarker( hps, 256 ), FALSE );
    check( "... PMERR_INV_MARKER_SYMBOL_ATTR", error(), PMERR_INV_MARKER_SYMBOL_ATTR );
    check( "a set that is no font", GpiSetMarkerSet( hps, 77 ), FALSE );
    check( "... PMERR_INV_MARKER_SET_ATTR", error(), PMERR_INV_MARKER_SET_ATTR );
    memset( &fattrs, 0, sizeof( fattrs ) );
    fattrs.usRecordLength = sizeof( fattrs );
    strcpy( fattrs.szFacename, "Courier" );
    GpiCreateLogFont( hps, NULL, 5, &fattrs );
    check( "GpiSetMarkerSet", GpiSetMarkerSet( hps, 5 ) && GpiQueryMarkerSet( hps ) == 5, TRUE );
    GpiErase( hps );
    GpiSetMarker( hps, '|' );
    size.cx = size.cy = MAKEFIXED( 40, 0 );
    GpiSetMarkerBox( hps, &size );
    GpiMarker( hps, two );
    check( "... a character of the font", red_in( hps, 45, 10, 55, 30 ) && !red_in( hps, 0, 0, 40, 99 ), TRUE );
    GpiSetMarkerSet( hps, LCID_DEFAULT );
    GpiDeleteSetId( hps, 5 );
    GpiSetMarker( hps, MARKSYM_DEFAULT );
}

static HPS   thread_hps;
static BOOL  thread_rc, thread_calls;
static ERRORID thread_error;

static VOID APIENTRY draw_thread( ULONG segment )
{
    HAB thread_hab = WinInitialize( 0 );
    if( thread_calls ) thread_rc = call( thread_hps, (LONG)segment, 0, 0 ) == GPI_OK;
    else thread_rc = GpiDrawSegment( thread_hps, (LONG)segment );
    thread_error = WinGetLastError( thread_hab );
    WinTerminate( thread_hab );
}

/* Segments 20 .. 29, each calling the one before ten times: ten thousand
 * million boxes, which only GpiSetStopDraw ends. */
static void stop_checks( HPS hps )
{
    LONG segment, i;
    TID  tid;

    GpiSetDrawingMode( hps, DM_RETAIN );
    unchained_box( hps, 20 );
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_OFF );
    for( segment = 21; segment < 30; segment++ ) {
        GpiOpenSegment( hps, segment );
        for( i = 0; i < 10; i++ ) call( hps, segment - 1, 0, 0 );
        GpiCloseSegment( hps );
    }
    GpiSetInitialSegmentAttrs( hps, ATTR_CHAINED, ATTR_ON );
    check( "no stop at first", GpiQueryStopDraw( hps ), SDW_OFF );
    thread_hps = hps;
    DosCreateThread( &tid, (PFNTHREAD)draw_thread, 29, 0, 65536 );
    WinGetLastError( hab );
    for( i = 0; i < 500 && GpiQueryAttrMode( hps ) != AM_ERROR; i++ ) DosSleep( 10 );
    check( "a space another thread draws in: PMERR_PS_BUSY", error(), PMERR_PS_BUSY );
    check( "GpiSetStopDraw", GpiSetStopDraw( hps, SDW_ON ) && GpiQueryStopDraw( hps ) == SDW_ON, TRUE );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "the drawing ends with a warning", thread_rc && ERRORIDERROR( thread_error ) == PMERR_STOP_DRAW_OCCURRED, TRUE );
    check( "nothing is drawn until it is cleared", GpiDrawSegment( hps, 20 ) && error() == PMERR_STOP_DRAW_OCCURRED, TRUE );
    GpiSetStopDraw( hps, SDW_OFF );
    check( "... then it is", GpiDrawSegment( hps, 20 ) && error() == 0, TRUE );
    /* The same of a segment called from outside one. */
    thread_calls = TRUE;
    DosCreateThread( &tid, (PFNTHREAD)draw_thread, 29, 0, 65536 );
    for( i = 0; i < 200 && GpiQueryAttrMode( hps ) != AM_ERROR; i++ ) DosSleep( 10 );
    check( "a space another thread calls a segment in", i < 200 && error() == PMERR_PS_BUSY, TRUE );
    GpiSetStopDraw( hps, SDW_ON );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "... it ends with a warning too", thread_rc && ERRORIDERROR( thread_error ) == PMERR_STOP_DRAW_OCCURRED, TRUE );
    GpiSetStopDraw( hps, SDW_OFF );
    GpiDeleteSegments( hps, 1, 99 );
    GpiSetDrawingMode( hps, DM_DRAW );
}

/* An 8 x 8 picture to (x, y). */
static LONG picture( HPS hps, LONG x, LONG y )
{
    static BYTE       bits[8 * 24];
    BITMAPINFOHEADER2 bmp;
    POINTL            p[4];
    memset( bits, 0x55, sizeof( bits ) );
    memset( &bmp, 0, sizeof( bmp ) );
    bmp.cbFix = 16;
    bmp.cx = bmp.cy = 8;
    bmp.cPlanes = 1; bmp.cBitCount = 24;
    p[0].x = x; p[0].y = y; p[1].x = x + 7; p[1].y = y + 7;
    p[2].x = p[2].y = 0; p[3].x = p[3].y = 8;
    return( GpiDrawBits( hps, bits, (PBITMAPINFO2)&bmp, 4, p, ROP_SRCCOPY, BBO_IGNORE ) );
}

/* What a segment leaves behind it: nothing. */
static void trace_checks( HPS hps )
{
    MATRIXLF m;
    POINTL   p;
    RECTL    r;

    GpiErase( hps );
    GpiSetDrawingMode( hps, DM_DRAW );
    GpiSetColor( hps, CLR_RED );
    box( hps, DRO_FILL, 0, 0, 9, 9 );
    matrix( &m, 30, 0 );
    GpiSetViewingTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE );
    GpiOpenSegment( hps, 1 );
    check( "a space saved in a segment", GpiSavePS( hps ) > 0, TRUE );
    GpiCloseSegment( hps );
    check( "... and restored after it", GpiRestorePS( hps, -1 ), TRUE );
    /* GpiQueryPel follows the transforms too. */
    check( "... is where it was", red( hps, 5, 5 ), TRUE );
    matrix( &m, 0, 0 );
    GpiSetViewingTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE );

    GpiSetDrawingMode( hps, DM_RETAIN );
    GpiOpenSegment( hps, 1 );
    GpiBeginArea( hps, BA_NOBOUNDARY );
    error();
    check( "the open segment deleted in an area", GpiDeleteSegment( hps, 1 ), TRUE );
    check( "... says so", error(), PMERR_AREA_INCOMPLETE );

    /* A picture's bounds are all of it, seen or not. */
    GpiOpenSegment( hps, 2 );
    check( "a picture kept", picture( hps, -20, -4 ), GPI_OK );
    GpiCloseSegment( hps );
    GpiSetDrawControl( hps, DCTL_BOUNDARY, DCTL_ON );
    GpiDrawSegment( hps, 2 );
    GpiQueryBoundaryData( hps, &r );
    check( "... its bounds", r.xLeft == -20 && r.yBottom == -4 && r.xRight == -13 && r.yTop == 3, TRUE );
    GpiSetDrawControl( hps, DCTL_BOUNDARY, DCTL_OFF );
    GpiDeleteSegment( hps, 2 );

    /* What a dynamic segment draws opaque is taken away too. */
    GpiErase( hps );
    segment_box( hps, 3, CLR_RED, 0 );
    GpiSetInitialSegmentAttrs( hps, ATTR_DYNAMIC, ATTR_ON );
    GpiOpenSegment( hps, 4 );
    picture( hps, 0, 0 );
    p.x = 20; p.y = 0;
    r.xLeft = 0; r.yBottom = 0; r.xRight = 9; r.yTop = 9;
    GpiSetBackColor( hps, CLR_BLUE );
    GpiCharStringPosAt( hps, &p, &r, CHS_OPAQUE, 1, " ", NULL );
    GpiCloseSegment( hps );
    GpiSetInitialSegmentAttrs( hps, ATTR_DYNAMIC, ATTR_OFF );
    GpiDrawChain( hps );
    check( "a dynamic picture", GpiDrawDynamics( hps ) && !red( hps, 5, 5 ), TRUE );
    check( "... and an opaque text", red( hps, 8, 8 ), TRUE );
    GpiRemoveDynamics( hps, 4, 4 );
    check( "... leave nothing", red( hps, 5, 5 ) && red( hps, 8, 8 ), TRUE );
    GpiDeleteSegments( hps, 1, 99 );
    GpiSetDrawingMode( hps, DM_DRAW );
    GpiSetColor( hps, CLR_DEFAULT );
}

/* What local identifiers stand for. */
static void identifier_checks( HPS hps, HBITMAP hbm )
{
    FATTRS fattrs, told;
    STR8   names[4], name;
    LONG   types[4], ids[4];
    SIZEL  size;
    KERNINGPAIRS pair;
    memset( &fattrs, 0, sizeof( fattrs ) );
    fattrs.usRecordLength = sizeof( fattrs );
    fattrs.fsSelection = FATTR_SEL_BOLD;
    strcpy( fattrs.szFacename, "Courier" );
    check( "no identifier yet", GpiQueryNumberSetIds( hps ), 0 );
    check( "GpiCreateLogFont", GpiCreateLogFont( hps, (PSTR8)"BOLDFONT", 7, &fattrs ), FONT_MATCH );
    check( "... needs the attributes", GpiCreateLogFont( hps, NULL, 8, NULL ) == GPI_ERROR && error() == PMERR_INV_FONT_ATTRS, TRUE );
    check( "a bitmap in a device context has no identifier", GpiSetBitmapId( hps, hbm, 9 ), FALSE );
    check( "... it is in use", error(), PMERR_BITMAP_IN_USE );
    memset( ids, 0xFF, sizeof( ids ) );
    check( "GpiQuerySetIds", GpiQuerySetIds( hps, 2, types, names, ids ), TRUE );
    check( "... a font", types[0] == LCIDT_FONT && ids[0] == 7 && memcmp( names[0], "BOLDFONT", 8 ) == 0, TRUE );
    check( "... and nothing more", types[1] == 0 && ids[1] == 0 && ids[2] == -1, TRUE );
    memset( &told, 0, sizeof( told ) );
    check( "GpiQueryLogicalFont", GpiQueryLogicalFont( hps, 7, &name, &told, sizeof( told ) ), TRUE );
    check( "... as it was made", memcmp( name, "BOLDFONT", 8 ) == 0 && memcmp( &told, &fattrs, sizeof( told ) ) == 0, TRUE );
    check( "... not of another", GpiQueryLogicalFont( hps, 8, &name, &told, sizeof( told ) ), FALSE );
    GpiSetCharSet( hps, 7 );
    check( "GpiQueryCharSet", GpiQueryCharSet( hps ), 7 );
    check( "a font in use is not deleted", GpiDeleteSetId( hps, 7 ), FALSE );
    check( "... it is in use", error(), PMERR_SETID_IN_USE );
    check( "... nor with all", GpiDeleteSetId( hps, LCID_ALL ), FALSE );
    GpiSetCharSet( hps, LCID_DEFAULT );
    check( "... afterwards it is", GpiDeleteSetId( hps, 7 ), TRUE );
    check( "... once", GpiDeleteSetId( hps, 7 ) == FALSE && error() == PMERR_SETID_NOT_FOUND, TRUE );
    check( "the default font may be another", GpiCreateLogFont( hps, NULL, LCID_DEFAULT, &fattrs ), FONT_MATCH );
    check( "... and the first again", GpiDeleteSetId( hps, LCID_DEFAULT ), TRUE );
    check( "GpiQueryDefCharBox", GpiQueryDefCharBox( hps, &size ) && size.cx > 0 && size.cy > 0, TRUE );
    check( "no kerning pairs", GpiQueryKerningPairs( hps, 1, &pair ), 0 );
}

static void color_checks( HPS hps )
{
    LONG table[8];
    check( "the nearest colour is the colour", GpiQueryNearestColor( hps, 0, 0x123456 ), 0x123456 );
    check( "... of three bytes", GpiQueryNearestColor( hps, 0, 0x01123456 ) == GPI_ALTERROR && error() == PMERR_INV_RGBCOLOR, TRUE );
    check( "GpiQueryColorData", GpiQueryColorData( hps, 5, table ), TRUE );
    check( "... the default table", table[QCD_LCT_FORMAT] == LCOLF_DEFAULT && table[QCD_LCT_LOINDEX] == 0
                                    && table[QCD_LCT_HIINDEX] == 15 && table[4] == 0, TRUE );
    check( "... is told", GpiQueryLogColorTable( hps, 0, 1, 8, table ) == 8 && table[0] == 0x0000FF && table[1] == 0xFF0000, TRUE );
    table[0] = 18; table[1] = 0x123456; table[2] = 19;
    check( "half a pair is no colour", GpiCreateLogColorTable( hps, 0, LCOLF_INDRGB, 0, 3, table ), FALSE );
    check( "... but a wrong count", error(), PMERR_INV_LENGTH_OR_COUNT );
    check( "GpiCreateLogColorTable", GpiCreateLogColorTable( hps, LCOL_PURECOLOR, LCOLF_INDRGB, 0, 2, table ), TRUE );
    check( "... has gaps", GpiQueryLogColorTable( hps, 0, 17, 8, table ) == 2 && table[0] == QLCT_NOTLOADED && table[1] == 0x123456, TRUE );
    check( "... and options", GpiQueryColorData( hps, 4, table ) && table[QCD_LCT_FORMAT] == LCOLF_INDRGB
                              && table[QCD_LCT_HIINDEX] == 18 && table[QCD_LCT_OPTIONS] == LCOL_PURECOLOR, TRUE );
    check( "GpiQueryRealColors", GpiQueryRealColors( hps, LCOLOPT_INDEX, 0x123456, 4, table ), 4 );
    check( "... with their indices", table[0] == 18 && table[1] == 0x123456 && table[2] == CLR_NOINDEX && table[3] == 0x123457, TRUE );
    GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_DEFAULT, 0, 0, NULL );
}

static void image_checks( HPS hps, HDC hdc )
{
    /* 10 pels wide: a frame, one pel open at its lower right. */
    static BYTE image[] = { 0xFF, 0xC0, 0x80, 0x40, 0x80, 0x40, 0xFF, 0x80 };
    IMAGEBUNDLE ib;
    POINTL p[4];
    SIZEL  size;
    LONG   caps;
    ib.lColor = CLR_RED; ib.lBackColor = CLR_BLUE; ib.usMixMode = FM_OVERPAINT; ib.usBackMixMode = BM_OVERPAINT;
    GpiSetAttrs( hps, PRIM_IMAGE, IBB_COLOR | IBB_BACK_COLOR | IBB_MIX_MODE | IBB_BACK_MIX_MODE, 0, &ib );
    GpiErase( hps );
    p[0].x = 20; p[0].y = 50;
    GpiMove( hps, p );
    size.cx = 10; size.cy = 4;
    check( "GpiImage", GpiImage( hps, 0, &size, sizeof( image ), image ), GPI_OK );
    check( "... its top row first", pel_at( hps, 29, 50 ) == CLR_RED && pel_at( hps, 20, 47 ) == CLR_RED, TRUE );
    check( "... its zeros in the back colour", pel_at( hps, 21, 49 ) == CLR_BLUE && pel_at( hps, 29, 47 ) == CLR_BLUE, TRUE );
    check( "... and no more", pel_at( hps, 30, 50 ) == CLR_BACKGROUND && pel_at( hps, 20, 51 ) == CLR_BACKGROUND
                              && pel_at( hps, 20, 46 ) == CLR_BACKGROUND, TRUE );
    GpiQueryCurrentPosition( hps, p );
    check( "... the position stays", p[0].x == 20 && p[0].y == 50, TRUE );
    check( "GpiImage's length must fit", GpiImage( hps, 0, &size, 7, image ) == GPI_ERROR && error() == PMERR_INV_IMAGE_DATA_LENGTH, TRUE );
    check( "... and its format", GpiImage( hps, 1, &size, 8, image ) == GPI_ERROR && error() == PMERR_INV_IMAGE_FORMAT, TRUE );

    DevQueryCaps( hdc, CAPS_RASTER_CAPS, 1, &caps );
    check( "the device fills floods", ( caps & CAPS_RASTER_FLOOD_FILL ) != 0, TRUE );
    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    box( hps, DRO_OUTLINE, 10, 10, 60, 60 );
    box( hps, DRO_OUTLINE, 30, 30, 40, 40 );
    GpiSetColor( hps, CLR_GREEN );
    p[0].x = p[0].y = 12;
    GpiMove( hps, p );
    check( "GpiFloodFill", GpiFloodFill( hps, FF_BOUNDARY, CLR_RED ), GPI_OK );
    check( "... up to the boundary", pel_at( hps, 11, 11 ) == CLR_GREEN && pel_at( hps, 59, 59 ) == CLR_GREEN && red( hps, 10, 10 ), TRUE );
    check( "... round what is in the way", pel_at( hps, 50, 35 ) == CLR_GREEN && pel_at( hps, 35, 35 ) == CLR_BACKGROUND, TRUE );
    check( "... and not outside", pel_at( hps, 9, 9 ), CLR_BACKGROUND );
    GpiSetColor( hps, CLR_BLUE );
    check( "... on a colour", GpiFloodFill( hps, FF_SURFACE, CLR_GREEN ) == GPI_OK && pel_at( hps, 50, 35 ) == CLR_BLUE, TRUE );
    check( "... that is there", GpiFloodFill( hps, FF_SURFACE, CLR_GREEN ) == GPI_ERROR && error() == PMERR_NO_FILL, TRUE );
    p[0].x = 500;
    GpiMove( hps, p );
    check( "... within the clip", GpiFloodFill( hps, FF_BOUNDARY, CLR_RED ) == GPI_ERROR && error() == PMERR_START_POINT_CLIPPED, TRUE );

    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    p[0].x = 5;  p[0].y = 5; p[1].x = 15; p[1].y = 5;
    p[2].x = 25; p[2].y = 5; p[3].x = 35; p[3].y = 5;
    check( "GpiPolyLineDisjoint", GpiPolyLineDisjoint( hps, 4, p ), GPI_OK );
    check( "... two lines", red( hps, 10, 5 ) && !red( hps, 20, 5 ) && red( hps, 30, 5 ), TRUE );
    check( "... of two points each", GpiPolyLineDisjoint( hps, 3, p ) == GPI_ERROR && error() == PMERR_INV_LENGTH_OR_COUNT, TRUE );
    GpiSetColor( hps, CLR_DEFAULT );
}

static void visible_checks( HPS hps, HDC hdc, HBITMAP hbm )
{
    RECTL  r;
    POINTL p;
    MATRIXLF m;
    SIZEL  size;
    HPS    screen;
    HDC    its;
    LONG   caps[2];
    r.xLeft = 10; r.yBottom = 10; r.xRight = 20; r.yTop = 20;
    GpiIntersectClipRectangle( hps, &r );
    p.x = 15; p.y = 15;
    check( "GpiPtVisible", GpiPtVisible( hps, &p ), PVIS_VISIBLE );
    p.x = 25;
    check( "... clipped", GpiPtVisible( hps, &p ), PVIS_INVISIBLE );
    r.xLeft = 12; r.xRight = 14; r.yBottom = 12; r.yTop = 14;
    check( "GpiRectVisible", GpiRectVisible( hps, &r ), RVIS_VISIBLE );
    r.xRight = 50;
    check( "... in part", GpiRectVisible( hps, &r ), RVIS_PARTIAL );
    r.xLeft = 40;
    check( "... clipped", GpiRectVisible( hps, &r ), RVIS_INVISIBLE );
    r.xLeft = 60;
    check( "... not turned round", GpiRectVisible( hps, &r ) == RVIS_ERROR && error() == PMERR_INV_RECT, TRUE );
    GpiSetClipRegion( hps, NULLHANDLE, NULL );
    /* An eighth of a turn: it stands on a corner at the left edge. */
    matrix( &m, 0, 0 );
    m.fxM11 = m.fxM12 = m.fxM22 = 46341; m.fxM21 = -46341;
    GpiSetModelTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE );
    r.xLeft = r.yBottom = 20; r.xRight = r.yTop = 30;
    check( "... turned", GpiRectVisible( hps, &r ), RVIS_PARTIAL );
    r.xLeft = 40; r.xRight = 50;
    check( "... in full", GpiRectVisible( hps, &r ), RVIS_VISIBLE );
    matrix( &m, 0, 0 );
    GpiSetModelTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE );

    size.cx = size.cy = 1;
    check( "a bitmap has no dimension", GpiQueryBitmapDimension( hbm, &size ) && size.cx == 0 && size.cy == 0, TRUE );
    size.cx = 254; size.cy = 508;
    check( "... until it is given one", GpiSetBitmapDimension( hbm, &size ), TRUE );
    size.cx = size.cy = 0;
    check( "... which it keeps", GpiQueryBitmapDimension( hbm, &size ) && size.cx == 254 && size.cy == 508, TRUE );

    check( "GpiQueryDevice", GpiQueryDevice( hps ) == hdc, TRUE );
    check( "... of no presentation space", GpiQueryDevice( NULLHANDLE ) == HDC_ERROR && error() == PMERR_INV_HPS, TRUE );
    screen = WinGetPS( HWND_DESKTOP );
    its = GpiQueryDevice( screen );
    check( "a window's presentation space has one too", its != NULLHANDLE && its == GpiQueryDevice( screen ), TRUE );
    check( "... that tells of the screen", DevQueryCaps( its, CAPS_WIDTH, 2, caps ) && caps[0] == WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), TRUE );
    WinReleasePS( screen );
    check( "... and goes with it", DevQueryCaps( its, CAPS_WIDTH, 2, caps ), FALSE );
}

static void driver_checks( void )
{
    STR32 names[2];
    STR64 texts[2];
    STR16 types[2];
    LONG  devices = 0, kinds = 0;
    check( "DevQueryDeviceNames", DevQueryDeviceNames( hab, "PDF.DRV", &devices, NULL, NULL, &kinds, NULL ), TRUE );
    check( "... counts", devices == 1 && kinds == 1, TRUE );
    devices = kinds = 2;
    check( "... and names", DevQueryDeviceNames( hab, "PDF", &devices, (PSTR32)names, (PSTR64)texts, &kinds, (PSTR16)types ) && devices == 1 && kinds == 1
                            && names[0][0] != 0 && texts[0][0] != 0 && strcmp( types[0], "PM_Q_RAW" ) == 0, TRUE );
    devices = -1;
    check( "... no fewer than none", DevQueryDeviceNames( hab, "PDF", &devices, (PSTR32)names, (PSTR64)texts, &kinds, (PSTR16)types ) == FALSE
                                     && error() == PMERR_INV_LENGTH_OR_COUNT, TRUE );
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
    preserve_checks( hps );
    call_checks( hps );
    chain_checks( hps );
    stop_checks( hps );
    trace_checks( hps );
    marker_checks( hps, hdc );
    identifier_checks( hps, hbm );
    color_checks( hps );
    image_checks( hps, hdc );
    visible_checks( hps, hdc, hbm );
    driver_checks();

    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_drawing_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
