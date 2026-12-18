/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_metafile_test.c - metafiles as recorded pictures (ADR-0212): a
 * metafile device context (DevOpenDC OD_METAFILE) with a presentation
 * space drawing on it, DevCloseDC giving the metafile, GpiCopyMetaFile
 * and GpiDeleteMetaFile, and the handles that are none; GpiPlayMetaFile
 * into a memory bitmap (the picture without its page, its description,
 * PMF_SUPPRESS, PMF_RESET) and into a window, pel for pel and through a
 * model transform that doubles it, shown for three seconds; the stored
 * bits read and set into another metafile, GpiSaveMetaFile (which
 * deletes the handle and replaces no file) and GpiLoadMetaFile, the
 * loaded picture played, and a file that is no metafile of Warpine's.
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

#define ID_TIMER 1

static HMF shown;

/* The window plays the metafile twice over its grey background: as it
 * was recorded, and doubled at (150, 20). */
static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL    r;
        HPS      hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        MATRIXLF m = { MAKEFIXED( 2, 0 ), 0, 0, 0, MAKEFIXED( 2, 0 ), 0, 150, 20, 1 };
        LONG     opts[ PMF_DEFAULTS + 1 ], segs = 0;
        char     desc[ 32 ];
        int      i;
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_PALEGRAY );
        for( i = 0; i <= PMF_DEFAULTS; i++ ) opts[ i ] = 0;
        GpiPlayMetaFile( hps, shown, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc );
        GpiSetModelTransformMatrix( hps, 9, &m, TRANSFORM_REPLACE );
        GpiPlayMetaFile( hps, shown, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc );
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_ERASEBACKGROUND:
        return( (MRESULT)FALSE );
    case WM_TIMER:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static LONG pel( HPS hps, LONG x, LONG y )
{
    POINTL p;
    p.x = x; p.y = y;
    return( GpiQueryPel( hps, &p ) );
}

/* Step 2: playing into a 100 x 60 memory bitmap filled green. */
static void play_checks( HAB hab, HMF hmf )
{
    SIZEL             sizl = { 0, 0 };
    BITMAPINFOHEADER2 bmih;
    HDC               hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    HPS               hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    HBITMAP           hbm;
    POINTL            p;
    LONG              opts[ PMF_DEFAULTS + 1 ], segs = 77;
    char              desc[ 32 ], cut[ 4 ];
    int               i;

    memset( &bmih, 0, sizeof bmih );
    bmih.cbFix = 16; bmih.cx = 100; bmih.cy = 60; bmih.cPlanes = 1; bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiSetColor( hps, CLR_GREEN );
    p.x = 0; p.y = 0; GpiMove( hps, &p );
    p.x = 99; p.y = 59; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    for( i = 0; i <= PMF_DEFAULTS; i++ ) opts[ i ] = 0;

    opts[ PMF_SUPPRESS ] = SUP_SUPPRESS;
    check( "PMF_SUPPRESS plays", GpiPlayMetaFile( hps, hmf, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc ), GPI_OK );
    check( "and draws nothing", pel( hps, 20, 20 ), CLR_GREEN );
    check( "but gives the description", strcmp( desc, "A blue box" ), 0 );
    check( "no segments", segs, 0 );
    opts[ PMF_SUPPRESS ] = SUP_DEFAULT;
    check( "GpiPlayMetaFile", GpiPlayMetaFile( hps, hmf, PMF_DEFAULTS + 1, opts, &segs, sizeof cut, cut ), GPI_OK );
    check( "the box, pel for pel", pel( hps, 20, 20 ) == CLR_BLUE && pel( hps, 60, 40 ) == CLR_BLUE, TRUE );
    check( "the page is not drawn", pel( hps, 5, 5 ) == CLR_GREEN && pel( hps, 61, 41 ) == CLR_GREEN, TRUE );
    check( "a description cut to its buffer", strcmp( cut, "A b" ), 0 );
    check( "without options", GpiPlayMetaFile( hps, hmf, 0, NULL, NULL, 0, NULL ), GPI_OK );
    GpiSetColor( hps, CLR_RED );
    check( "the colour stays", GpiQueryColor( hps ), CLR_RED );
    opts[ PMF_RESET ] = RES_RESET;
    check( "PMF_RESET plays", GpiPlayMetaFile( hps, hmf, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc ), GPI_OK );
    check( "and resets the presentation space", GpiQueryColor( hps ) != CLR_RED, TRUE );
    opts[ PMF_RESET ] = 7;
    check( "an option that is none", GpiPlayMetaFile( hps, hmf, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc ), GPI_ERROR );
    check( "PMERR_INV_PLAY_METAFILE_OPTION", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_PLAY_METAFILE_OPTION );
    opts[ PMF_RESET ] = RES_DEFAULT;
    check( "a metafile that is none", GpiPlayMetaFile( hps, 0x1234, PMF_DEFAULTS + 1, opts, &segs, sizeof desc, desc ), GPI_ERROR );
    check( "PMERR_INV_HMF again", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_HMF );

    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
}

static HMF record( HAB hab, PSZ text );

static BYTE bits[ 65536 ];

/* The colour metafile `hmf` plays at (20,20) of a green memory bitmap. */
static LONG played( HAB hab, HMF hmf )
{
    SIZEL             sizl = { 0, 0 };
    BITMAPINFOHEADER2 bmih;
    HDC               hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    HPS               hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    HBITMAP           hbm;
    POINTL            p;
    LONG              got;

    memset( &bmih, 0, sizeof bmih );
    bmih.cbFix = 16; bmih.cx = 100; bmih.cy = 60; bmih.cPlanes = 1; bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiSetColor( hps, CLR_GREEN );
    p.x = 0; p.y = 0; GpiMove( hps, &p );
    p.x = 99; p.y = 59; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiPlayMetaFile( hps, hmf, 0, NULL, NULL, 0, NULL );
    got = pel( hps, 20, 20 );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( got );
}

/* Step 3: the stored bits, saving and loading. */
static void store_checks( HAB hab, HMF hmf )
{
    DEVOPENSTRUC dop;
    HDC          hdc;
    HMF          empty, loaded;
    LONG         len = GpiQueryMetaFileLength( hmf ), half;
    ULONG        action, wrote;
    HFILE        h;
    char         desc[ 32 ];
    PSZ          file = "METATEST.MET", other = "METAIBM.MET";

    DosDelete( file );
    DosDelete( other );
    check( "GpiQueryMetaFileLength", len > 28 && len < (LONG)sizeof bits, TRUE );
    check( "GpiQueryMetaFileBits", GpiQueryMetaFileBits( hmf, 0, len, bits ), TRUE );
    check( "Warpine's stored form", memcmp( bits, "WRPMETA\x1A", 8 ), 0 );
    check( "bits past the end", GpiQueryMetaFileBits( hmf, 1, len, bits + 32768 ), FALSE );
    check( "PMERR_INV_METAFILE_LENGTH", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_METAFILE_LENGTH );
    check( "an offset past the end", GpiQueryMetaFileBits( hmf, len + 1, 0, bits + 32768 ), FALSE );
    check( "PMERR_INV_METAFILE_OFFSET", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_METAFILE_OFFSET );
    check( "no length of no metafile", GpiQueryMetaFileLength( 0x1234 ), GPI_ALTERROR );

    /* Into an empty metafile, in two parts. */
    memset( &dop, 0, sizeof dop );
    dop.pszDriverName = "DISPLAY";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE );
    empty = DevCloseDC( hdc );
    check( "an empty metafile plays nothing", played( hab, empty ), CLR_GREEN );
    half = len / 2;
    check( "GpiSetMetaFileBits, the first part", GpiSetMetaFileBits( empty, 0, half, bits ), TRUE );
    check( "the second", GpiSetMetaFileBits( empty, half, len - half, bits + half ), TRUE );
    check( "the bits became its picture", played( hab, empty ), CLR_BLUE );
    check( "of the same length", GpiQueryMetaFileLength( empty ), len );

    /* Bits that are no whole metafile are none to save. */
    {
        HMF half_set = GpiCopyMetaFile( hmf );
        GpiSetMetaFileBits( half_set, 0, 14, (PBYTE)"not a metafile" );
        check( "bits half set are not saved", GpiSaveMetaFile( half_set, file ), FALSE );
        check( "PMERR_INV_METAFILE for them", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_METAFILE );
        GpiDeleteMetaFile( half_set );
    }

    /* Saved, the handle is gone; a file is not replaced. */
    check( "GpiSaveMetaFile", GpiSaveMetaFile( empty, file ), TRUE );
    check( "deletes the handle", GpiDeleteMetaFile( empty ), FALSE );
    check( "and replaces no file", GpiSaveMetaFile( hmf, file ), FALSE );
    check( "the error of an open refused", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_DOSOPEN_FAILURE );
    check( "the unsaved metafile lives on", GpiQueryMetaFileLength( hmf ), len );
    loaded = GpiLoadMetaFile( hab, file );
    check( "GpiLoadMetaFile", loaded != NULLHANDLE, TRUE );
    check( "the loaded picture", played( hab, loaded ), CLR_BLUE );
    desc[ 0 ] = 0;
    {
        SIZEL sizl = { 0, 0 };
        HDC   mem = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
        HPS   hps = GpiCreatePS( hab, mem, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
        LONG  opts[ PMF_SUPPRESS + 1 ] = { 0, 0, 0, 0, 0, SUP_SUPPRESS };
        GpiPlayMetaFile( hps, loaded, PMF_SUPPRESS + 1, opts, NULL, sizeof desc, desc );
        GpiDestroyPS( hps );
        DevCloseDC( mem );
    }
    check( "and its description", strcmp( desc, "A blue box" ), 0 );
    check( "is deleted too", GpiDeleteMetaFile( loaded ), TRUE );
    check( "no file", GpiLoadMetaFile( hab, "NOSUCH.MET" ), NULLHANDLE );
    check( "the same error", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_DOSOPEN_FAILURE );

    /* A file starting as IBM's metafiles do is none of Warpine's. */
    DosOpen( other, &h, &action, 0, 0, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
             OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
    DosWrite( h, "\x5A\x00\x10\xD3\xA8\xA8\x00\x00\x00 not Warpine's stored form", 44, &wrote );
    DosClose( h );
    check( "another format", GpiLoadMetaFile( hab, other ), NULLHANDLE );
    check( "PMERR_INV_METAFILE", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INV_METAFILE );
    DosDelete( file );
    DosDelete( other );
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
    GpiSetColor( hps, CLR_RED );
    p.x = 10; p.y = 50; GpiMove( hps, &p );
    p.x = 60; p.y = 70; GpiLine( hps, &p );
    GpiSetColor( hps, CLR_BLACK );
    p.x = 10; p.y = 80;
    GpiCharStringAt( hps, &p, 8, "Metafile" );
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
    ULONG        fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST;
    HWND         frame, client;
    QMSG         qmsg;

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
    play_checks( hab, hmf );
    store_checks( hab, hmf );

    /* The same metafile in a window, for a look. */
    shown = hmf;
    WinRegisterClass( hab, "Metafile", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "Metafile", "A played metafile", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 40, 420, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_TIMER, 3000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    check( "is deleted", GpiDeleteMetaFile( hmf ), TRUE );

    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_metafile_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
