/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_metafile_test.c - metafiles as recorded pictures (ADR-0212): a
 * metafile device context (DevOpenDC OD_METAFILE) with a presentation
 * space drawing on it, DevCloseDC giving the metafile, GpiCopyMetaFile
 * and GpiDeleteMetaFile, and the handles that are none.
 *
 * Each check prints "pm_metafile_test: <name>: ok" or ": FAIL ...", then
 * "pm_metafile_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_DOS
#define INCL_GPIMETAFILES
#define INCL_GPIERRORS
#define INCL_WINERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_metafile_test: %s: ok\n", name ); }
    else printf( "pm_metafile_test: %s: FAIL got %ld want %ld\n", name, got, want );
}

/* A metafile of a blue box from (10,10) to (60,40), described `text`. */
static HMF record( HAB hab, PSZ text )
{
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    HDC          hdc;
    HPS          hps;
    POINTL       p;

    memset( &dop, 0, sizeof dop );
    dop.pszDriverName = "DISPLAY";
    dop.pszComment = text;
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 5, (PDEVOPENDATA)&dop, NULLHANDLE );
    if( hdc == DEV_ERROR ) return( NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    GpiSetColor( hps, CLR_BLUE );
    p.x = 10; p.y = 10; GpiMove( hps, &p );
    p.x = 60; p.y = 40; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    return( DevCloseDC( hdc ) );
}

int main( void )
{
    HAB          hab = WinInitialize( 0 );
    HMQ          hmq = WinCreateMsgQueue( hab, 0 );
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    HDC          hdc;
    HPS          hps;
    HMF          hmf, copy;

    /* Step 1: the device context and the handles. */
    memset( &dop, 0, sizeof dop );
    dop.pszDriverName = "DISPLAY";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE );
    check( "a metafile device context", hdc != DEV_ERROR, TRUE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    check( "a presentation space on it", hps != NULLHANDLE, TRUE );
    check( "which draws", GpiSetColor( hps, CLR_RED ), TRUE );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    hmf = DevCloseDC( hdc );
    check( "DevCloseDC gives the metafile", hmf != DEV_ERROR && hmf != DEV_OK, TRUE );
    check( "the device context is closed", DevCloseDC( hdc ), DEV_ERROR );
    copy = GpiCopyMetaFile( hmf );
    check( "GpiCopyMetaFile", copy != NULLHANDLE && copy != hmf, TRUE );
    check( "GpiDeleteMetaFile", GpiDeleteMetaFile( hmf ), TRUE );
    check( "once", GpiDeleteMetaFile( hmf ), FALSE );
    check( "PMERR_INV_HMF", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_HMF );
    check( "a deleted metafile is not copied", GpiCopyMetaFile( hmf ), NULLHANDLE );
    check( "the copy lives on", GpiDeleteMetaFile( copy ), TRUE );
    hmf = record( hab, "A blue box" );
    check( "a recording with a description", hmf != NULLHANDLE, TRUE );
    check( "is deleted", GpiDeleteMetaFile( hmf ), TRUE );

    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_metafile_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
