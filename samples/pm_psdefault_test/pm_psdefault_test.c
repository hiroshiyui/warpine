/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_psdefault_test.c - a presentation space's default values (the PM
 * Reference's GpiSetDef* calls), on a memory presentation space: a new
 * default changes a current value that is at the default, never one set
 * otherwise, and GpiResetPS restores the defaults, which it keeps.
 *
 *   - GpiSetDefArcParams / GpiQueryDefArcParams;
 *   - GpiSetDefAttrs / GpiQueryDefAttrs: the line colour's default, used
 *     by GpiResetPS and GpiSetAttrs' default mask; an invalid value
 *     changes nothing;
 *   - GpiSetDefViewingLimits / GpiQueryDefViewingLimits.
 *
 * Each check prints "pm_psdefault_test: <name>: ok" or ": FAIL ...", then
 * "pm_psdefault_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_DOSMODULEMGR
#include <os2.h>
#include <stdio.h>

/* GpiQueryArcParams (PMGPI.422) is in neither Open Watcom's pmgpi.h nor
 * its import library: found by ordinal. */
#define ORD_GPIQUERYARCPARAMS 422
typedef BOOL ( APIENTRY *QUERYARC )( HPS, PARCPARAMS );
static QUERYARC query_arc;

static BOOL query_arc_params( HPS hps, PARCPARAMS p )
{
    return( query_arc != NULL && query_arc( hps, p ) );
}

static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_psdefault_test: %s: ok\n", name ); }
    else printf( "pm_psdefault_test: %s: FAIL got %ld want %ld\n", name, got, want );
}

static void arc_checks( HPS hps )
{
    ARCPARAMS a;
    check( "the initial default arc: a unit circle",
           GpiQueryDefArcParams( hps, &a ) && a.lP == 1 && a.lQ == 1 && a.lR == 0 && a.lS == 0, TRUE );
    a.lP = 2; a.lQ = 1; a.lR = 0; a.lS = 0;
    check( "GpiSetDefArcParams", GpiSetDefArcParams( hps, &a ), TRUE );
    a.lP = 0;
    query_arc_params( hps, &a );
    check( "the current arc at the default follows it", a.lP, 2 );
    a.lP = 5; a.lQ = 5;
    GpiSetArcParams( hps, &a );
    a.lP = 3; a.lQ = 1;
    GpiSetDefArcParams( hps, &a );
    query_arc_params( hps, &a );
    check( "a set one stays", a.lP, 5 );
    GpiResetPS( hps, GRES_ATTRS );
    query_arc_params( hps, &a );
    check( "GpiResetPS restores the default", a.lP == 3 && a.lQ == 1, TRUE );
    GpiQueryDefArcParams( hps, &a );
    check( "and keeps it", a.lP, 3 );
}

/* The colour lines are drawn in: the bundle holds the default too. */
static LONG line_color( HPS hps )
{
    LINEBUNDLE lb;
    lb.lColor = CLR_ERROR;
    GpiQueryAttrs( hps, PRIM_LINE, LBB_COLOR, &lb );
    return( lb.lColor );
}

static void attr_checks( HPS hps )
{
    LINEBUNDLE lb;
    lb.lColor = CLR_BLUE;
    check( "GpiSetDefAttrs: the line colour", GpiSetDefAttrs( hps, PRIM_LINE, LBB_COLOR, &lb ), TRUE );
    check( "the current colour at the default follows it", line_color( hps ), CLR_BLUE );
    GpiSetColor( hps, CLR_RED );
    lb.lColor = CLR_GREEN;
    GpiSetDefAttrs( hps, PRIM_LINE, LBB_COLOR, &lb );
    check( "a set colour stays", line_color( hps ), CLR_RED );
    lb.lColor = 0;
    check( "GpiQueryDefAttrs", GpiQueryDefAttrs( hps, PRIM_LINE, LBB_COLOR, &lb ) && lb.lColor == CLR_GREEN, TRUE );
    GpiSetAttrs( hps, PRIM_LINE, LBB_COLOR, LBB_COLOR, &lb );
    check( "GpiSetAttrs' default mask takes it", line_color( hps ), CLR_GREEN );
    GpiSetColor( hps, CLR_RED );
    GpiResetPS( hps, GRES_ATTRS );
    check( "GpiResetPS takes it", line_color( hps ), CLR_GREEN );
    lb.lColor = CLR_PINK;
    lb.usType = 99;
    check( "an invalid line type refused", GpiSetDefAttrs( hps, PRIM_LINE, LBB_COLOR | LBB_TYPE, &lb ), FALSE );
    GpiQueryDefAttrs( hps, PRIM_LINE, LBB_COLOR, &lb );
    check( "... and the colour's default unchanged", lb.lColor, CLR_GREEN );
}

static void limit_checks( HPS hps )
{
    RECTL r = { 10, 10, 19, 19 }, got;
    check( "GpiSetDefViewingLimits", GpiSetDefViewingLimits( hps, &r ), TRUE );
    check( "GpiQueryDefViewingLimits", GpiQueryDefViewingLimits( hps, &got ) && got.xRight == 19, TRUE );
    GpiQueryViewingLimits( hps, &got );
    check( "the current limits at the default follow them", got.xLeft == 10 && got.yTop == 19, TRUE );
    r.xLeft = 0; r.yBottom = 0; r.xRight = 49; r.yTop = 49;
    GpiSetViewingLimits( hps, &r );
    r.xLeft = 5; r.yBottom = 5; r.xRight = 9; r.yTop = 9;
    GpiSetDefViewingLimits( hps, &r );
    GpiQueryViewingLimits( hps, &got );
    check( "set limits stay", got.xRight, 49 );
    GpiResetPS( hps, GRES_ATTRS );
    GpiQueryViewingLimits( hps, &got );
    check( "GpiResetPS restores the default limits", got.xLeft == 5 && got.xRight == 9, TRUE );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    SIZEL sizl = { 0, 0 };
    HDC   hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    HPS   hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    HMODULE gpi;
    check( "PMGPI.422 found", DosLoadModule( NULL, 0, "PMGPI", &gpi ) == 0
           && DosQueryProcAddr( gpi, ORD_GPIQUERYARCPARAMS, NULL, (PFN *)&query_arc ) == 0, TRUE );
    check( "a memory presentation space", hps != NULLHANDLE, TRUE );
    arc_checks( hps );
    attr_checks( hps );
    limit_checks( hps );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_psdefault_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
