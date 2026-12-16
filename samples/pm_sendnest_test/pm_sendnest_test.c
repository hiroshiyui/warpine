/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_sendnest_test.c - a window procedure that sends itself messages
 * without end
 *
 * Each WinSendMsg to a window of the calling thread is a call into the
 * program that Warpine makes on the same thread, one host frame deep for
 * each nested send. A procedure sending itself a message again and again
 * would grow those frames until the host ran out of memory; Warpine stops
 * at its nesting limit (security review 2026-12-08): the send past it is
 * not made and returns 0, as a window procedure returning 0 would. The
 * program checks, on its own:
 *
 *   the sends nest a few hundred deep and then stop: the procedure is
 *   entered at most WARPINE_LIMIT times (512, Warpine's own limit,
 *   unverified) and at least far enough to show nesting works;
 *   every level returns, the outermost send with the depth reached;
 *   once they have unwound, a send is made again (the limit is on depth,
 *   not on the number of sends);
 *   a second runaway nesting stops the same way;
 *   a modal dialog run at the deepest level (WinProcessDlg), where its
 *   procedure could not be called, ends at once with DID_ERROR instead of
 *   waiting for ever (review of c390ac8f); at the top level, a dialog runs
 *   and its procedure dismisses it as usual.
 *
 * Each check is written to stdout:
 *
 *   pm_sendnest_test: <name>: ok
 *   pm_sendnest_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_sendnest_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOSFILEMGR
#include <os2.h>
#include <string.h>

#define WM_NEST      ( WM_USER + 1 )
#define WM_ECHO      ( WM_USER + 2 )
/* Far beyond any nesting limit: without one the host would run out. */
#define RUNAWAY      1000000L
#define MIN_DEPTH    100L
#define WARPINE_LIMIT 512L
#define WM_DISMISS   ( WM_USER + 3 )
#define DISMISSED    7

static HAB   hab;
static int   n_checks = 0;
static int   n_passed = 0;
static LONG  depth = 0, deepest = 0, unwound = 0;
/* A dialog to run at the deepest level, and what WinProcessDlg returned. */
static HWND  deep_dlg = NULLHANDLE;
static LONG  deep_rc = -1;

/* ---------- helpers (no libc printf) ---------- */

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

static void check( const char *name, LONG got, LONG want )
{
    char line[160];
    char *p = append_str( line, "pm_sendnest_test: " );
    p = append_str( p, name );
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
    write_stdout( line );
    n_checks++;
}

/* ---------- the window ---------- */

static MRESULT EXPENTRY NestProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_NEST: {
        LONG below;
        depth++;
        if( depth > deepest ) deepest = depth;
        /* Send itself the next level; a send that is not made returns 0. */
        below = depth < RUNAWAY ? (LONG)WinSendMsg( hwnd, WM_NEST, 0, 0 ) : 0;
        /* Only a send that was not made returns 0: the deepest level. */
        if( below == 0 && deep_dlg != NULLHANDLE ) {
            deep_rc = (LONG)WinProcessDlg( deep_dlg );
            deep_dlg = NULLHANDLE;
        }
        depth--;
        unwound++;
        /* The outermost level answers with the depth the nesting reached. */
        return (MRESULT)( below > deepest ? below : deepest );
    }
    case WM_ECHO:
        return mp1;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* ---------- dialogs ---------- */

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_DISMISS ) {
        WinDismissDlg( hwnd, DISMISSED );
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static BYTE tmpl[64];

static void put16( int off, USHORT v ) { tmpl[off] = (BYTE)v; tmpl[off + 1] = (BYTE)( v >> 8 ); }

/* A dialog template in memory: the header and one frame, no controls. */
static HWND make_dialog( void )
{
    memset( tmpl, 0, sizeof tmpl );
    put16( 0, 48 ); put16( 4, 850 ); put16( 6, 14 );
    /* The DLGTITEM: no children, the frame class (atom 1), "Dlg" at 44. */
    put16( 14 + 6, 1 ); put16( 14 + 8, 4 ); put16( 14 + 10, 44 );
    put16( 14 + 12, FS_DLGBORDER );
    put16( 14 + 16, 10 ); put16( 14 + 18, 10 ); put16( 14 + 20, 100 ); put16( 14 + 22, 50 );
    put16( 14 + 24, 100 ); put16( 14 + 26, 0xFFFF ); put16( 14 + 28, 0xFFFF );
    memcpy( tmpl + 44, "Dlg", 4 );
    return WinCreateDlg( HWND_DESKTOP, NULLHANDLE, DlgProc, (PDLGTEMPLATE)tmpl, NULL );
}

static void runaway( HWND hwnd, const char *round )
{
    char  name[80];
    LONG  reached;

    depth = deepest = unwound = 0;
    reached = (LONG)WinSendMsg( hwnd, WM_NEST, 0, 0 );
    append_str( append_str( name, round ), " nesting stops below the limit" );
    check( name, deepest >= MIN_DEPTH && deepest <= WARPINE_LIMIT, TRUE );
    append_str( append_str( name, round ), " every level returned" );
    check( name, unwound, deepest );
    append_str( append_str( name, round ), " the outermost send returns the depth" );
    check( name, reached, deepest );
    append_str( append_str( name, round ), " back at the top" );
    check( name, depth, 0 );
}

int main( void )
{
    HMQ   hmq;
    HWND  hwnd;
    char  line[64];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "SendNest", NestProc, 0, 0 );
    hwnd = WinCreateWindow( HWND_OBJECT, "SendNest", "", 0, 0, 0, 0, 0,
                            NULLHANDLE, HWND_TOP, 1, NULL, NULL );
    check( "object window made", hwnd != NULLHANDLE, TRUE );

    deep_dlg = make_dialog();
    check( "a dialog made", deep_dlg != NULLHANDLE, TRUE );
    runaway( hwnd, "first" );
    check( "a modal dialog at the deepest level ends with DID_ERROR", deep_rc, DID_ERROR );
    check( "a send after the nesting unwound is made", (LONG)WinSendMsg( hwnd, WM_ECHO, (MPARAM)1234, 0 ), 1234 );
    runaway( hwnd, "second" );
    {
        HWND dlg = make_dialog();
        WinPostMsg( dlg, WM_DISMISS, 0, 0 );
        check( "a modal dialog at the top level is dismissed by its procedure", (LONG)WinProcessDlg( dlg ), DISMISSED );
        /* "It does not destroy the dialog window" (WinDismissDlg). */
        check( "WinProcessDlg leaves the dialog to its caller", WinIsWindow( hab, dlg ), TRUE );
        check( "... hidden", WinIsWindowVisible( dlg ), FALSE );
        check( "WinDestroyWindow then destroys it", WinDestroyWindow( dlg ), TRUE );
    }

    WinDestroyWindow( hwnd );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );

    append_long( append_str( append_str( line, "pm_sendnest_test: done " ), "" ), n_passed );
    append_long( append_str( line + strlen( line ), "/" ), n_checks );
    append_str( line + strlen( line ), "\r\n" );
    write_stdout( line );
    return n_passed == n_checks ? 0 : 1;
}
