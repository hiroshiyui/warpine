/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_print_test.c - printing to Warpine's PDF printer (ADR-0202): a
 * queued printer DC (DevOpenDC OD_QUEUED, queue "PDF" or none), a
 * presentation space associated with it, a document of two pages
 * (DevEscape DEVESC_STARTDOC, drawing, DEVESC_NEWFRAME, DEVESC_ENDDOC),
 * then the PDF file the job left in C:\SPOOL, read back: its header, its
 * two pages and its end. Runs with WARPINE_PAPER=a4 (ADR-0238).
 *
 * Each check prints "pm_print_test: <name>: ok" or ": FAIL ...", then
 * "pm_print_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* The PM Reference's DevEscape results, not in Open Watcom's pmdev.h. */
#ifndef DEVESC_NOTIMPLEMENTED
#define DEVESC_NOTIMPLEMENTED 0L
#endif

static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_print_test: %s: ok\n", name ); }
    else printf( "pm_print_test: %s: FAIL got %ld want %ld\n", name, got, want );
}

/* How often `needle` occurs in the `len` bytes at `hay`. */
static int count( const char *hay, ULONG len, const char *needle )
{
    ULONG n = strlen( needle ), i;
    int c = 0;
    for( i = 0; i + n <= len; i++ ) if( memcmp( hay + i, needle, n ) == 0 ) c++;
    return( c );
}

static char file[ 65536 ];

static void spool_checks( USHORT job )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 found;
    ULONG        n = 1, got = 0, action;
    HFILE        h;
    char         path[ 300 ];
    check( "the job left a PDF file in C:\\SPOOL",
           DosFindFirst( "C:\\SPOOL\\REPORT-*.PDF", &dir, FILE_NORMAL, &found, sizeof found, &n, FIL_STANDARD ), 0 );
    DosFindClose( dir );
    sprintf( path, "C:\\SPOOL\\REPORT-%u.PDF", job );
    check( "named after the document and the job's number", strcmp( found.achName + 7, path + 16 ) == 0, TRUE );
    check( "it opens", DosOpen( path, &h, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                                OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ), 0 );
    DosRead( h, file, sizeof file, &got );
    DosClose( h );
    check( "a PDF 1.4 header", got > 9 && memcmp( file, "%PDF-1.4\n", 9 ) == 0, TRUE );
    check( "two pages", count( file, got, "/Type /Page " ), 2 );
    check( "one picture, of what is XORed", count( file, got, "/Subtype /Image" ), 1 );
    check( "fonts for the text", count( file, got, "/ToUnicode " ) > 0, TRUE );
    check( "the document's title", count( file, got, "/Title (Report)" ), 1 );
    check( "its end", got > 6 && memcmp( file + got - 6, "%%EOF\n", 6 ) == 0, TRUE );
}

int main( void )
{
    HAB          hab = WinInitialize( 0 );
    HMQ          hmq = WinCreateMsgQueue( hab, 0 );
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    HDC          hdc;
    HPS          hps;
    LONG         caps[ 2 ], esc = DEVESC_NEWFRAME, out = 2;
    USHORT       job = 0;
    RECTL        r;
    POINTL       p;

    memset( &dop, 0, sizeof dop );
    dop.pszLogAddress = "LPT9Q";
    dop.pszDriverName = "PDF";
    check( "a queue that is not there", DevOpenDC( hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE ), DEV_ERROR );
    dop.pszLogAddress = "PDF";
    hdc = DevOpenDC( hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE );
    check( "the PDF printer's queue", hdc != DEV_ERROR, TRUE );
    check( "DevQueryCaps", DevQueryCaps( hdc, CAPS_WIDTH, 2, caps ), TRUE );
    check( "an A4 page at 96 dpi", caps[ 0 ] == 794 && caps[ 1 ] == 1123, TRUE );
    check( "DEVESC_QUERYESCSUPPORT: NEWFRAME", DevEscape( hdc, DEVESC_QUERYESCSUPPORT, 4, (PBYTE)&esc, NULL, NULL ), DEV_OK );
    esc = DEVESC_DRAFTMODE;
    check( "DEVESC_QUERYESCSUPPORT: not DRAFTMODE", DevEscape( hdc, DEVESC_QUERYESCSUPPORT, 4, (PBYTE)&esc, NULL, NULL ), DEVESC_NOTIMPLEMENTED );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    check( "a presentation space on it", hps != NULLHANDLE, TRUE );
    check( "DEVESC_STARTDOC", DevEscape( hdc, DEVESC_STARTDOC, 7, (PBYTE)"Report", NULL, NULL ), DEV_OK );
    GpiSetColor( hps, CLR_BLUE );
    p.x = 100; p.y = 100; GpiMove( hps, &p );
    p.x = 600; p.y = 900; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiSetColor( hps, CLR_RED );
    p.x = 100; p.y = 1000; GpiCharStringAt( hps, &p, 9, "Page one." );
    GpiSetLineType( hps, LINETYPE_SHORTDASH );
    p.y = 990; GpiMove( hps, &p );
    p.x = 600; GpiLine( hps, &p );
    GpiSetLineType( hps, LINETYPE_SOLID );
    GpiSetMix( hps, FM_XOR );       /* no PDF has this: a picture of it */
    p.x = 550; p.y = 850; GpiMove( hps, &p );
    p.x = 649; p.y = 949; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiSetMix( hps, FM_OVERPAINT );
    check( "DEVESC_NEWFRAME", DevEscape( hdc, DEVESC_NEWFRAME, 0, NULL, NULL, NULL ), DEV_OK );
    r.xLeft = 100; r.yBottom = 500; r.xRight = 700; r.yTop = 560;
    WinDrawText( hps, -1, "The second page", &r, CLR_BLACK, CLR_WHITE, DT_LEFT | DT_VCENTER );
    check( "DEVESC_ENDDOC", DevEscape( hdc, DEVESC_ENDDOC, 0, NULL, &out, (PBYTE)&job ), DEV_OK );
    check( "the job's number", out == 2 && job != 0, TRUE );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    check( "DevCloseDC", DevCloseDC( hdc ), DEV_OK );
    spool_checks( job );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_print_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
