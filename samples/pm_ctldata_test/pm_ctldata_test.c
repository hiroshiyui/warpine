/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_ctldata_test.c - control data from a resource script, and the
 * slider / value set notifications that ask the owner
 *
 * The dialog of pm_ctldata_test.rc (wrc) holds a slider whose SLDCDATA
 * comes from CTLDATA (scale 1: 6 increments), a value set whose VSCDATA
 * comes from CTLDATA (2 x 3 items) and a circular slider. The program
 * checks:
 *
 *   - the slider has ticks 0..5 and no tick 6 (SLM_QUERYTICKPOS);
 *   - the value set has item (2, 3) and no row 3 (VM_QUERYITEMATTR);
 *   - WM_HELP sent to the value set gives its owner VN_HELP with the
 *     cursor's row and column;
 *   - the circular slider asks its owner for the background
 *     (CSN_QUERYBACKGROUNDCOLOR), which it answers with CLR_PALEGRAY;
 *
 * then closes the dialog after a second. Each check is written to stdout:
 *
 *   pm_ctldata_test: <name>: ok
 *   pm_ctldata_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_ctldata_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDSLIDER
#define INCL_WINSTDVALSET
#define INCL_WINCIRCULARSLIDER
#include <os2.h>
#include <string.h>
#include "pm_ctldata_test.h"

#define ID_TIMER 1

static int   n_checks = 0;
static int   n_passed = 0;
static int   n_help = 0, n_bg_query = 0;
static ULONG help_mp2 = 0;

static char *append_str( char *p, const char *s )
{
    while( *s ) *p++ = *s++;
    *p = '\0';
    return p;
}

static char *append_long( char *p, LONG n )
{
    char  tmp[12];
    int   i = 0;
    ULONG u = n < 0 ? (ULONG)-n : (ULONG)n;
    if( n < 0 ) *p++ = '-';
    do { tmp[i++] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    while( i ) *p++ = tmp[--i];
    *p = '\0';
    return p;
}

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, LONG got, LONG want )
{
    char  line[160];
    char *p = append_str( append_str( line, "pm_ctldata_test: " ), what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_long( append_str( p, ": FAIL got " ), got );
        append_str( append_long( append_str( p, " want " ), want ), "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

static void initial_checks( HWND dlg )
{
    HWND slider = WinWindowFromID( dlg, ID_SLIDER );
    HWND vs = WinWindowFromID( dlg, ID_VALUESET );

    check( "SLDCDATA: tick 5 has a place",
           (LONG)WinSendMsg( slider, SLM_QUERYTICKPOS, MPFROMSHORT( 5 ), 0 ) != SLDERR_INVALID_PARAMETERS, TRUE );
    check( "... there is no tick 6",
           (LONG)WinSendMsg( slider, SLM_QUERYTICKPOS, MPFROMSHORT( 6 ), 0 ), SLDERR_INVALID_PARAMETERS );
    check( "VSCDATA: item (2, 3) exists",
           (LONG)WinSendMsg( vs, VM_QUERYITEMATTR, MPFROM2SHORT( 2, 3 ), 0 ) != VSERR_INVALID_PARAMETERS, TRUE );
    check( "... there is no row 3",
           (LONG)WinSendMsg( vs, VM_QUERYITEMATTR, MPFROM2SHORT( 3, 1 ), 0 ), VSERR_INVALID_PARAMETERS );

    /* Help on the value set: its owner hears VN_HELP. */
    WinSendMsg( vs, VM_SELECTITEM, MPFROM2SHORT( 2, 2 ), 0 );
    WinSendMsg( vs, WM_HELP, 0, 0 );
}

static void final_checks( void )
{
    check( "WM_HELP: VN_HELP", n_help, 1 );
    check( "... with the cursor's row", SHORT1FROMMP( (MPARAM)help_mp2 ), 2 );
    check( "... and column", SHORT2FROMMP( (MPARAM)help_mp2 ), 2 );
    check( "CSN_QUERYBACKGROUNDCOLOR asked", n_bg_query > 0, TRUE );
}

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        initial_checks( hwnd );
        WinStartTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER, 1000 );
        return (MRESULT)FALSE;
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_VALUESET && SHORT2FROMMP( mp1 ) == VN_HELP ) {
            n_help++;
            help_mp2 = (ULONG)mp2;
            return 0;
        }
        if( SHORT1FROMMP( mp1 ) == ID_DIAL && SHORT2FROMMP( mp1 ) == CSN_QUERYBACKGROUNDCOLOR ) {
            n_bg_query++;
            return (MRESULT)CLR_PALEGRAY;
        }
        return 0;
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) == ID_TIMER ) {
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            final_checks();
            WinDismissDlg( hwnd, DID_OK );
            return 0;
        }
        break;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HAB  hab = WinInitialize( 0 );
    HMQ  hmq = WinCreateMsgQueue( hab, 0 );
    char line[48];

    WinDlgBox( HWND_DESKTOP, HWND_DESKTOP, DlgProc, NULLHANDLE, ID_DLG, NULL );
    append_str( append_long( append_str( append_long( append_str( line, "pm_ctldata_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
