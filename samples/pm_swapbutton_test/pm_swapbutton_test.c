/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_swapbutton_test.c - SV_SWAPBUTTON and the double-click values, under
 * Warpine
 *
 * The PM Reference (WinQuerySysValue): SV_SWAPBUTTON is "TRUE if pointing
 * device buttons are swapped"; SV_CXDBLCLK / SV_CYDBLCLK are the
 * double-click sensitive area, by default the system font's character
 * width and half its character height.
 *
 * The program sets SV_SWAPBUTTON TRUE; the integration test clicks the left
 * button on the client, which must arrive as WM_BUTTON2DOWN / UP. The
 * program then sets it FALSE again, and the next left click arrives as
 * WM_BUTTON1DOWN. Each check is written to stdout:
 *
 *   pm_swapbutton_test: <name>: ok
 *   pm_swapbutton_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_swapbutton_test: done <passed>/<total>" when it ends
 * (after the second click, or after ten seconds).
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define ID_MAIN    1
#define ID_TIMEOUT 1
#define TIMEOUT_MS 10000

static int  n_checks = 0, n_passed = 0;
static int  clicks = 0;
static LONG first_down = 0, first_up = 0, second_down = 0;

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
    char  line[200];
    char *p = append_str( line, "pm_swapbutton_test: " );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        p = append_long( p, want );
        append_str( p, "\r\n" );
    }
    n_checks++;
    write_stdout( line );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_BUTTON1DOWN:
    case WM_BUTTON2DOWN:
        if( clicks == 0 ) first_down = (LONG)msg;
        else if( clicks == 1 ) {
            second_down = (LONG)msg;
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return( (MRESULT)TRUE );
    case WM_BUTTON1UP:
    case WM_BUTTON2UP:
        if( clicks == 0 ) {
            first_up = (LONG)msg;
            /* Back to the buttons as they are for the next click. */
            WinSetSysValue( HWND_DESKTOP, SV_SWAPBUTTON, FALSE );
        }
        clicks++;
        return( (MRESULT)TRUE );
    case WM_TIMER:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    HWND  frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    char  line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    check( "SV_CXDBLCLK: a positive width", WinQuerySysValue( HWND_DESKTOP, SV_CXDBLCLK ) > 0, TRUE );
    check( "SV_CYDBLCLK: a positive height", WinQuerySysValue( HWND_DESKTOP, SV_CYDBLCLK ) > 0, TRUE );
    check( "WinSetSysValue(SV_SWAPBUTTON, TRUE)", WinSetSysValue( HWND_DESKTOP, SV_SWAPBUTTON, TRUE ), TRUE );
    WinRegisterClass( hab, "SwapTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "SwapTest",
                                "PM Swap Button Test", WS_VISIBLE, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 32, 32, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_TIMEOUT, TIMEOUT_MS );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    check( "swapped: a left click is WM_BUTTON2DOWN", first_down, WM_BUTTON2DOWN );
    check( "  and its release WM_BUTTON2UP", first_up, WM_BUTTON2UP );
    check( "not swapped: a left click is WM_BUTTON1DOWN", second_down, WM_BUTTON1DOWN );

    p = append_str( line, "pm_swapbutton_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
