/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_framectl_test.c - frame controls as windows (ADR-0142), under Warpine
 *
 * The PM Reference: a standard frame's title bar, system menu and
 * minimize / maximize buttons are child windows with the identities
 * FID_TITLEBAR (class WC_TITLEBAR), FID_SYSMENU and FID_MINMAX; a program
 * may destroy one, or add one (WinCreateFrameControls), and send the frame
 * WM_UPDATEFRAME with the flags of the controls that changed, and the frame
 * lays itself out again. WinSetWindowText on the frame sets its title.
 *
 * The program checks the controls of a FCF_TITLEBAR | FCF_SYSMENU |
 * FCF_MINMAX frame, the title bar's text and highlight (TBM_SETHILITE /
 * TBM_QUERYHILITE), then destroys the title bar and the min / max control:
 * after WM_UPDATEFRAME the client is taller and WinWindowFromID finds
 * neither; WinCreateFrameControls brings the title bar back. The title
 * bar's controls are formatted with the others (WM_QUERYFRAMECTLCOUNT,
 * WM_FORMATFRAME), the title between the system menu and the min / max
 * control; FS_SIZEBORDER taken from the style, then the vertical scroll
 * bar destroyed, and WM_UPDATEFRAME sent each time, the client is wider. Each check is
 * written to stdout:
 *
 *   pm_framectl_test: <name>: ok
 *   pm_framectl_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_framectl_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define ID_MAIN 1

static int n_checks = 0, n_passed = 0;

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
    char *p = append_str( line, "pm_framectl_test: " );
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

#define WM_PING     (WM_USER + 1)
#define ID_PINGCMD  42

/* What the client's procedure got: WM_PING and WM_COMMAND, with the
 * window each was for. */
static ULONG got_ping;
static HWND  ping_hwnd;
static ULONG got_command;
static HWND  command_hwnd;

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PING ) {
        got_ping++;
        ping_hwnd = hwnd;
        return( (MRESULT)7 );
    }
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == ID_PINGCMD ) {
        got_command++;
        command_hwnd = hwnd;
        return( 0 );
    }
    if( msg == WM_PAINT ) {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static LONG client_cy( HWND client )
{
    SWP swp;
    WinQueryWindowPos( client, &swp );
    return( swp.cy );
}

int main( void )
{
    HAB        hab;
    HMQ        hmq;
    QMSG       qmsg;
    HWND       frame, client, title, minmax;
    ULONG      flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINMAX | FCF_SIZEBORDER | FCF_VERTSCROLL;
    SWP        swp[8], tpos, mpos;
    LONG       n, cx;
    FRAMECDATA fcd;
    char       text[64], line[64], *p;
    LONG       cy;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "FrameCtlTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "FrameCtlTest",
                                "Frame Controls", WS_VISIBLE, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 32, 32, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW );

    title = WinWindowFromID( frame, FID_TITLEBAR );
    minmax = WinWindowFromID( frame, FID_MINMAX );
    check( "FID_TITLEBAR exists", title != NULLHANDLE, TRUE );
    check( "FID_SYSMENU exists", WinWindowFromID( frame, FID_SYSMENU ) != NULLHANDLE, TRUE );
    check( "FID_MINMAX exists", minmax != NULLHANDLE, TRUE );
    text[0] = '\0';
    WinQueryWindowText( title, sizeof( text ), text );
    check( "the title bar's text is the frame's", strcmp( text, "Frame Controls" ), 0 );
    WinSetWindowText( title, "Renamed" );
    text[0] = '\0';
    WinQueryWindowText( frame, sizeof( text ), text );
    check( "WinSetWindowText on the title bar titles the frame", strcmp( text, "Renamed" ), 0 );
    check( "TBM_SETHILITE", (LONG)WinSendMsg( title, TBM_SETHILITE, MPFROMSHORT( TRUE ), 0 ), TRUE );
    check( "TBM_QUERYHILITE", (LONG)WinSendMsg( title, TBM_QUERYHILITE, 0, 0 ), TRUE );
    WinSendMsg( title, TBM_SETHILITE, MPFROMSHORT( FALSE ), 0 );
    check( "TBM_SETHILITE(FALSE) holds", (LONG)WinSendMsg( title, TBM_QUERYHILITE, 0, 0 ), FALSE );

    /* The title bar's controls are formatted with the others: the title
     * between the system menu and the min / max control. */
    n = (LONG)WinSendMsg( frame, WM_QUERYFRAMECTLCOUNT, 0, 0 );
    check( "WM_QUERYFRAMECTLCOUNT: system menu, title bar, min / max, scroll bar, client", n, 5 );
    check( "WM_FORMATFRAME fills them", (LONG)WinSendMsg( frame, WM_FORMATFRAME, MPFROMP( swp ), 0 ), 5 );
    WinQueryWindowPos( title, &tpos );
    WinQueryWindowPos( minmax, &mpos );
    check( "the title bar ends where the min / max control starts", tpos.x + tpos.cx, mpos.x );
    check( "... both in the title bar row", tpos.y == mpos.y && tpos.cy == mpos.cy && tpos.cy > 0, TRUE );

    /* The size border goes (the client, left of the scroll bar, takes its
     * width), then the scroll bar. */
    cx = WinQueryWindowPos( client, &tpos ) ? tpos.cx : 0;
    WinSetWindowBits( frame, QWL_STYLE, 0, FS_SIZEBORDER );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_SIZEBORDER ), 0 );
    WinQueryWindowPos( client, &tpos );
    check( "no FS_SIZEBORDER after WM_UPDATEFRAME: the client wider", tpos.cx > cx, TRUE );
    cx = tpos.cx;
    WinDestroyWindow( WinWindowFromID( frame, FID_VERTSCROLL ) );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_VERTSCROLL ), 0 );
    WinQueryWindowPos( client, &tpos );
    check( "no scroll bar after WM_UPDATEFRAME: the client wider again", tpos.cx > cx, TRUE );

    /* The title bar and the buttons go. */
    cy = client_cy( client );
    WinDestroyWindow( title );
    WinDestroyWindow( minmax );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_TITLEBAR | FCF_MINMAX ), 0 );
    check( "after WM_UPDATEFRAME: no FID_TITLEBAR", WinWindowFromID( frame, FID_TITLEBAR ), 0 );
    check( "... no FID_MINMAX", WinWindowFromID( frame, FID_MINMAX ), 0 );
    check( "... the client taller", client_cy( client ) > cy, TRUE );

    /* WinCreateFrameControls brings the title bar back. */
    memset( &fcd, 0, sizeof( fcd ) );
    fcd.cb = sizeof( fcd );
    fcd.flCreateFlags = FCF_TITLEBAR;
    check( "WinCreateFrameControls(FCF_TITLEBAR)", WinCreateFrameControls( frame, &fcd, "Back" ), TRUE );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_TITLEBAR ), 0 );
    check( "... FID_TITLEBAR again", WinWindowFromID( frame, FID_TITLEBAR ) != NULLHANDLE, TRUE );
    check( "... the client as tall as before", client_cy( client ), cy );

    /* Round nine P2: the frame's messages are the frame control's; it
     * passes WM_COMMAND on to the client, not an application message. */
    check( "WinSendMsg(frame, WM_USER + 1) does not reach the client", (LONG)WinSendMsg( frame, WM_PING, 0, 0 ), 0 );
    check( "... its procedure saw nothing", got_ping, 0 );
    check( "WinSendMsg(client, WM_USER + 1) does", (LONG)WinSendMsg( client, WM_PING, 0, 0 ), 7 );
    check( "... with the client's handle", ping_hwnd == client, TRUE );
    WinSendMsg( frame, WM_COMMAND, MPFROMSHORT( ID_PINGCMD ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    check( "a WM_COMMAND sent to the frame reaches the client", got_command, 1 );
    check( "... with the client's handle", command_hwnd == client, TRUE );
    got_ping = 0;
    WinPostMsg( frame, WM_PING, 0, 0 );
    WinPostMsg( frame, WM_COMMAND, MPFROMSHORT( ID_PINGCMD ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    WinPostMsg( frame, WM_QUIT, 0, 0 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );
    check( "a posted WM_USER + 1 to the frame does not reach the client", got_ping, 0 );
    check( "a posted WM_COMMAND to the frame does", got_command, 2 );

    WinPostMsg( frame, WM_QUIT, 0, 0 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    p = append_str( line, "pm_framectl_test: done " );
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
