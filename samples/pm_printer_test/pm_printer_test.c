/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_printer_test.c - what the PDF printer is and how a job is set up
 * (ADR-0238): its job properties (DevPostDeviceModes: how long, the
 * defaults, the dialog, in which the script picks the next paper on its
 * side and then cancels another), its forms (DevQueryHardcopyCaps), its
 * information context (DevOpenDC OD_INFO), and a page of the paper chosen,
 * read back from the PDF file.
 *
 * Each check prints "pm_printer_test: <name>: ok" or ": FAIL ...", then
 * "pm_printer_test: done <passed>/<total>". Runs with WARPINE_PAPER=a4.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_SPL
#define INCL_SPLDOSPRINT
#define INCL_DOS
#define INCL_ERRORS
#define INCL_GPIERRORS
#define INCL_SPLERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define DRIVER "PDF"
#define DEVICE "Warpine PDF Printer"
#define FORMS  7

static int passed, total;
static HAB hab;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "pm_printer_test: %s: ok\n", name ); }
    else printf( "pm_printer_test: %s: FAIL got %ld (0x%lx) want %ld\n", name, (long)got, (unsigned long)got, (long)want );
    fflush( stdout );
}

static void check_str( const char *name, const char *got, const char *want )
{
    total++;
    if( got && strcmp( got, want ) == 0 ) { passed++; printf( "pm_printer_test: %s: ok\n", name ); }
    else printf( "pm_printer_test: %s: FAIL got \"%s\" want \"%s\"\n", name, got ? got : "(null)", want );
    fflush( stdout );
}

static LONG last_error( void ) { return( (LONG)ERRORIDERROR( WinGetLastError( hab ) ) ); }

/* A printer's device context, with job properties or without. */
static HDC open_printer( LONG type, const char *driver, PDRIVDATA props )
{
    DEVOPENSTRUC dop;
    memset( &dop, 0, sizeof( dop ) );
    dop.pszLogAddress = "PDF";
    dop.pszDriverName = (PSZ)driver;
    dop.pdriv = props;
    dop.pszDataType = "PM_Q_STD";
    return( DevOpenDC( hab, type, "*", 4, (PDEVOPENDATA)&dop, NULLHANDLE ) );
}

/* Whether the page of `hdc` is `cx` x `cy` pels. */
static BOOL page_is( HDC hdc, LONG cx, LONG cy )
{
    LONG caps[2] = { 0, 0 };
    return( DevQueryCaps( hdc, CAPS_WIDTH, 2, caps ) && caps[0] == cx && caps[1] == cy );
}

/* ---------- job properties ---------- */

static BYTE props[64], other[64];
#define PROPS ( (PDRIVDATA)props )

static void check_job_properties( void )
{
    LONG size = DevPostDeviceModes( hab, NULL, DRIVER, DEVICE, NULL, DPDM_POSTJOBPROP );
    HDC  hdc;

    check( "job properties have a size", size > (LONG)sizeof( DRIVDATA ) && size <= (LONG)sizeof( props ), TRUE );
    check( "the defaults", DevPostDeviceModes( hab, PROPS, DRIVER, DEVICE, NULL, DPDM_QUERYJOBPROP ), DEV_OK );
    check( "they are as long as that", PROPS->cb, size );
    check_str( "and the device's", PROPS->szDeviceName, DEVICE );
    check( "the printer itself has nothing to set", DevPostDeviceModes( hab, PROPS, DRIVER, DEVICE, NULL, DPDM_CHANGEPROP ), DPDM_NONE );
    check( "another driver", DevPostDeviceModes( hab, PROPS, "PSCRIPT", "", NULL, DPDM_QUERYJOBPROP ), DPDM_ERROR );
    check( "is not found", last_error(), PMERR_DRIVER_NOT_FOUND );
    hdc = open_printer( OD_INFO, DRIVER, PROPS );
    check( "an information context's page: A4", page_is( hdc, 794, 1123 ), TRUE );
    DevCloseDC( hdc );
    memset( other, 'x', sizeof( other ) );
    check( "another driver's data", open_printer( OD_QUEUED, DRIVER, (PDRIVDATA)other ), DEV_ERROR );
    check( "is refused", last_error(), PMERR_INV_DRIVER_DATA );
    check( "another driver's printer", open_printer( OD_QUEUED, "PSCRIPT", NULL ), DEV_ERROR );
    check( "is not there", last_error(), PMERR_INV_DRIVER_NAME );
}

/* The dialog: the script presses Down (A5), Tab, Right (Landscape) and
 * Enter; the second time Down and Esc. */
static void check_dialog( void )
{
    HDC hdc;
    check( "the dialog", DevPostDeviceModes( hab, PROPS, DRIVER ".Warpine PDF Printer", DEVICE, NULL, DPDM_POSTJOBPROP ), DEV_OK );
    hdc = open_printer( OD_INFO, DRIVER, PROPS );
    check( "what was chosen: A5 on its side", page_is( hdc, 794, 559 ), TRUE );
    DevCloseDC( hdc );
    memcpy( other, props, sizeof( other ) );
    check( "cancelled", DevPostDeviceModes( hab, PROPS, DRIVER, DEVICE, NULL, DPDM_POSTJOBPROP ), DEV_OK );
    check( "it changes nothing", memcmp( other, props, sizeof( other ) ), 0 );
}

/* ---------- the forms ---------- */

static void check_forms( void )
{
    HCINFO info[FORMS + 1];
    HDC    hdc = open_printer( OD_INFO, DRIVER, PROPS );
    int    i, current = -1, currents = 0;

    check( "the forms", DevQueryHardcopyCaps( hdc, 0, 0, NULL ), FORMS );
    memset( info, 0x55, sizeof( info ) );
    check( "are told, no more than there are", DevQueryHardcopyCaps( hdc, 0, FORMS + 1, info ), FORMS );
    for( i = 0; i < FORMS; i++ ) if( info[i].flAttributes == HCAPS_CURRENT ) { current = i; currents++; }
    check( "one is the job's", currents, 1 );
    if( current < 0 ) current = 0;
    check_str( "by its name", info[current].szFormname, "A5" );
    check( "its sides in millimetres", info[current].cx == 210 && info[current].cy == 148, TRUE );
    check( "printed to its edges", info[current].xLeftClip == 0 && info[current].yTopClip == 148 && info[current].xPels == 794
                                   && info[current].yPels == 559, TRUE );
    check( "from a form past the last", DevQueryHardcopyCaps( hdc, FORMS, 1, info ), DQHC_ERROR );
    check( "there is none", last_error(), PMERR_INV_FORMS_CODE );
    DevCloseDC( hdc );
}

/* ---------- a page ---------- */

static char file[ 32768 ];

/* The PDF file of job `job` of a document whose files begin with `name`:
 * read into `file`, and how much of it. */
static ULONG read_job( const char *name, USHORT job, const char *extension )
{
    char  path[ 80 ];
    HFILE h;
    ULONG action, got = 0;
    sprintf( path, "C:\\SPOOL\\%s-%u.%s", name, job, extension );
    memset( file, 0, sizeof( file ) );
    if( DosOpen( path, &h, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) return( 0 );
    DosRead( h, file, sizeof( file ) - 1, &got );
    DosClose( h );
    return( got );
}

static BOOL holds( ULONG len, const char *text )
{
    ULONG n = strlen( text ), i;
    for( i = 0; i + n <= len; i++ ) if( memcmp( file + i, text, n ) == 0 ) return( TRUE );
    return( FALSE );
}

static void check_page( void )
{
    SIZEL  sizl = { 0, 0 };
    LONG   out = sizeof( USHORT );
    USHORT job = 0;
    ULONG  len;
    HDC    hdc = open_printer( OD_QUEUED, DRIVER, PROPS );
    HPS    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    POINTL p;

    check( "a printer with these job properties", hps != NULLHANDLE && page_is( hdc, 794, 559 ), TRUE );
    DevEscape( hdc, DEVESC_STARTDOC, 5, (PBYTE)"Card", NULL, NULL );
    p.x = 700; p.y = 20; GpiMove( hps, &p );
    p.x = 780; p.y = 540; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    check( "its job", DevEscape( hdc, DEVESC_ENDDOC, 0, NULL, &out, (PBYTE)&job ), DEV_OK );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    len = read_job( "CARD", job, "PDF" );
    check( "the PDF page is A5 on its side", holds( len, "/MediaBox [0 0 595.50 419.25]" ), TRUE );
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    HMQ   hmq;
    ULONG fcf = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND  frame, client;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "PrinterTest", WndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fcf, "PrinterTest", "The PDF printer", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 60, 60, 480, 360, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );

    check_job_properties();
    check_dialog();
    check_forms();
    check_page();
    printf( "pm_printer_test: done %d/%d\n", passed, total );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
