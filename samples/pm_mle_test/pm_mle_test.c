/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_mle_test.c - the MLE's text messages (ADR-0148): MLM_QUERYCHANGED /
 * MLM_SETCHANGED, MLM_INSERT, MLM_DELETE, MLM_QUERYTEXTLENGTH,
 * MLM_SETTEXTLIMIT / MLM_QUERYTEXTLIMIT, MLM_SEARCH (find, select the
 * match, change all), MLM_QUERYUNDO / MLM_UNDO / MLM_RESETUNDO, and
 * MLN_CHANGE to the owner.
 *
 * A GUI script then clicks into the MLE (at screen (200, 300)) and types
 * "xyz": one MLM_UNDO takes all three characters away. A timer ends the
 * program. Each check is written to stdout:
 *
 *   pm_mle_test: <name>: ok
 *   pm_mle_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_mle_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define ID_MAIN  1
#define ID_MLE   10
#define ID_TIMER 1

static int  n_checks = 0, n_passed = 0;
static int  n_changes = 0, ticks = 0;
static HWND mle = NULLHANDLE;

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
    char *p = append_str( line, "pm_mle_test: " );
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

/* The MLE's text equals `want`. */
static BOOL text_is( const char *want )
{
    char text[128];
    WinQueryWindowText( mle, sizeof( text ), text );
    return( strcmp( text, want ) == 0 );
}

#define SEND( m, a, b ) ( (LONG)WinSendMsg( mle, m, MPFROMLONG( a ), MPFROMLONG( b ) ) )

static void message_checks( void )
{
    MLE_SEARCHDATA sd;

    WinSetWindowText( mle, "Hello world" );
    check( "MLM_SETCHANGED returns the old flag", SEND( MLM_SETCHANGED, FALSE, 0 ), FALSE );
    check( "MLM_QUERYCHANGED: unchanged", SEND( MLM_QUERYCHANGED, 0, 0 ), FALSE );
    check( "MLM_QUERYTEXTLENGTH", SEND( MLM_QUERYTEXTLENGTH, 0, 0 ), 11 );

    SEND( MLM_SETSEL, 5, 5 );
    check( "MLM_INSERT: bytes inserted", (LONG)WinSendMsg( mle, MLM_INSERT, MPFROMP( ", big" ), 0 ), 5 );
    check( "  the text", text_is( "Hello, big world" ), TRUE );
    check( "  the changed flag set", SEND( MLM_QUERYCHANGED, 0, 0 ), TRUE );
    check( "MLM_QUERYUNDO: something to undo", SEND( MLM_QUERYUNDO, 0, 0 ) != 0, TRUE );
    check( "MLM_UNDO", SEND( MLM_UNDO, 0, 0 ), TRUE );
    check( "  the text before", text_is( "Hello world" ), TRUE );
    SEND( MLM_UNDO, 0, 0 );
    check( "  undone again: redone", text_is( "Hello, big world" ), TRUE );
    SEND( MLM_RESETUNDO, 0, 0 );
    check( "MLM_RESETUNDO: nothing to undo", SEND( MLM_QUERYUNDO, 0, 0 ), 0 );

    check( "MLM_DELETE: characters deleted", SEND( MLM_DELETE, 5, 5 ), 5 );
    check( "  the text", text_is( "Hello world" ), TRUE );

    memset( &sd, 0, sizeof( sd ) );
    sd.cb = sizeof( sd );
    sd.pchFind = "WORLD";
    sd.cchFind = -1;
    sd.iptStart = 0;
    sd.iptStop = -1;
    check( "MLM_SEARCH: found, case ignored",
           (LONG)WinSendMsg( mle, MLM_SEARCH, MPFROMLONG( MLFSEARCH_SELECTMATCH ), MPFROMP( &sd ) ), TRUE );
    check( "  at", sd.iptStart, 6 );
    check( "  its length", sd.cchFound, 5 );
    check( "  selected", SEND( MLM_QUERYSEL, MLFQS_MINMAXSEL, 0 ), 6 | ( 11 << 16 ) );
    sd.iptStart = 0;
    check( "MLM_SEARCH: case-sensitive, not found",
           (LONG)WinSendMsg( mle, MLM_SEARCH, MPFROMLONG( MLFSEARCH_CASESENSITIVE ), MPFROMP( &sd ) ), FALSE );
    sd.pchFind = "o";
    sd.pchReplace = "0";
    sd.cchReplace = -1;
    sd.iptStart = 0;
    check( "MLM_SEARCH: change all",
           (LONG)WinSendMsg( mle, MLM_SEARCH, MPFROMLONG( MLFSEARCH_CHANGEALL ), MPFROMP( &sd ) ), TRUE );
    check( "  the text", text_is( "Hell0 w0rld" ), TRUE );

    check( "MLM_SETTEXTLIMIT below the text: by how much", SEND( MLM_SETTEXTLIMIT, 4, 0 ), 7 );
    check( "MLM_SETTEXTLIMIT", SEND( MLM_SETTEXTLIMIT, 12, 0 ), 0 );
    check( "MLM_QUERYTEXTLIMIT", SEND( MLM_QUERYTEXTLIMIT, 0, 0 ), 12 );
    SEND( MLM_SETSEL, 11, 11 );
    check( "MLM_INSERT past the limit: nothing", (LONG)WinSendMsg( mle, MLM_INSERT, MPFROMP( "!!" ), 0 ), 0 );
    SEND( MLM_SETTEXTLIMIT, 0, 0 );
    WinSetWindowText( mle, "" );
    SEND( MLM_RESETUNDO, 0, 0 );
}

/* Import, export and their formats, the formatted lengths, the selected
 * text, the tab stop, refresh and the format rectangle. */
static void transfer_checks( void )
{
    char   buf[64], sel[16];
    IPT    ipt;
    ULONG  cb, fl = 0;
    POINTL fmt[2];

    WinSetWindowText( mle, "" );
    memset( buf, 0, sizeof( buf ) );
    check( "MLM_SETIMPORTEXPORT", (LONG)WinSendMsg( mle, MLM_SETIMPORTEXPORT, MPFROMP( buf ), MPFROMLONG( sizeof( buf ) ) ), TRUE );
    check( "MLM_FORMAT MLFIE_NOTRANS: the previous format", SEND( MLM_FORMAT, MLFIE_NOTRANS, 0 ), MLFIE_CFTEXT );
    check( "MLM_FORMAT MLFIE_RTF refused", SEND( MLM_FORMAT, MLFIE_RTF, 0 ), MLFIE_NOTRANS );
    check( "MLM_FORMAT MLFIE_CFTEXT", SEND( MLM_FORMAT, MLFIE_CFTEXT, 0 ), MLFIE_NOTRANS );
    strcpy( buf, "one\r\ntwo" );
    ipt = 0;
    check( "MLM_IMPORT: bytes imported", (LONG)WinSendMsg( mle, MLM_IMPORT, MPFROMP( &ipt ), MPFROMLONG( 8 ) ), 8 );
    check( "  the insertion point past them, a line break as one", ipt, 7 );
    check( "MLM_QUERYTEXTLENGTH: a line break as one", SEND( MLM_QUERYTEXTLENGTH, 0, 0 ), 7 );
    check( "MLM_QUERYLINELENGTH: the line and its break", SEND( MLM_QUERYLINELENGTH, 0, 0 ), 4 );
    check( "  the text", text_is( "one\r\ntwo" ), TRUE );
    check( "  two lines", SEND( MLM_QUERYLINECOUNT, 0, 0 ), 2 );
    check( "MLM_QUERYFORMATTEXTLENGTH, CR LF", SEND( MLM_QUERYFORMATTEXTLENGTH, 0, 7 ), 8 );
    check( "MLM_QUERYFORMATLINELENGTH: the first line and its end", SEND( MLM_QUERYFORMATLINELENGTH, 0, 0 ), 5 );
    SEND( MLM_FORMAT, MLFIE_NOTRANS, 0 );
    check( "  the length with LF", SEND( MLM_QUERYFORMATTEXTLENGTH, 0, 7 ), 7 );
    memset( buf, 0, sizeof( buf ) );
    ipt = 0;
    cb = 5;
    check( "MLM_EXPORT: bytes written, whole characters", (LONG)WinSendMsg( mle, MLM_EXPORT, MPFROMP( &ipt ), MPFROMP( &cb ) ), 5 );
    check( "  the text with LF", strcmp( buf, "one\nt" ) == 0, TRUE );
    check( "  the insertion point after it", ipt, 5 );
    check( "  the count left", cb, 0 );
    cb = 32;
    check( "MLM_EXPORT: the rest", (LONG)WinSendMsg( mle, MLM_EXPORT, MPFROMP( &ipt ), MPFROMP( &cb ) ), 2 );
    check( "  and nothing more", (LONG)WinSendMsg( mle, MLM_EXPORT, MPFROMP( &ipt ), MPFROMP( &cb ) ), 0 );
    SEND( MLM_FORMAT, MLFIE_CFTEXT, 0 );
    SEND( MLM_SETSEL, 2, 6 );
    memset( sel, 'x', sizeof( sel ) );
    check( "MLM_QUERYSELTEXT: bytes and the NUL", (LONG)WinSendMsg( mle, MLM_QUERYSELTEXT, MPFROMP( sel ), 0 ), 6 );
    check( "  the selection with CR LF", strcmp( sel, "e\r\ntw" ) == 0, TRUE );
    check( "MLM_INSERT: a line break as one", (LONG)WinSendMsg( mle, MLM_INSERT, MPFROMP( "E\r\nTW" ), 0 ), 4 );
    check( "  in the window's text CR LF", text_is( "onE\r\nTWo" ), TRUE );
    check( "  and in its length", WinQueryWindowTextLength( mle ), 8 );
    check( "MLM_SETTABSTOP", SEND( MLM_SETTABSTOP, 40, 0 ), 40 );
    check( "MLM_QUERYTABSTOP", SEND( MLM_QUERYTABSTOP, 0, 0 ), 40 );
    check( "MLM_DISABLEREFRESH", SEND( MLM_DISABLEREFRESH, 0, 0 ), TRUE );
    check( "MLM_ENABLEREFRESH", SEND( MLM_ENABLEREFRESH, 0, 0 ), TRUE );
    /* A POINTL each: the width and the height. */
    fmt[0].x = 120;
    fmt[0].y = 50;
    fmt[1].x = fmt[1].y = 77;
    check( "MLM_SETFORMATRECT", (LONG)WinSendMsg( mle, MLM_SETFORMATRECT, MPFROMP( &fmt[0] ), MPFROMLONG( MLFFMTRECT_LIMITHORZ ) ), TRUE );
    memset( &fmt[0], 0, sizeof( fmt[0] ) );
    check( "MLM_QUERYFORMATRECT", (LONG)WinSendMsg( mle, MLM_QUERYFORMATRECT, MPFROMP( &fmt[0] ), MPFROMP( &fl ) ), TRUE );
    check( "  its width", fmt[0].x, 120 );
    check( "  its height", fmt[0].y, 50 );
    check( "  nothing written after it", fmt[1].x == 77 && fmt[1].y == 77, TRUE );
    check( "  its flags", fl, MLFFMTRECT_LIMITHORZ );
    /* With word wrap the format rectangle's width breaks the lines. */
    SEND( MLM_SETWRAP, TRUE, 0 );
    WinSetWindowText( mle, "a few words that wrap in a narrow format rectangle" );
    check( "word wrap at the format rectangle's width: several lines", SEND( MLM_QUERYLINECOUNT, 0, 0 ) > 1, TRUE );
    WinSendMsg( mle, MLM_SETFORMATRECT, 0, MPFROMLONG( MLFFMTRECT_MATCHWINDOW ) );
    check( "  the window's width again: one line", SEND( MLM_QUERYLINECOUNT, 0, 0 ), 1 );
    SEND( MLM_SETWRAP, FALSE, 0 );
    WinSetWindowText( mle, "" );
    SEND( MLM_RESETUNDO, 0, 0 );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_CHANGE ) n_changes++;
        return 0;
    case WM_TIMER:
        ticks++;
        if( ticks == 3 ) {
            /* Posted: they have arrived by now. */
            check( "MLN_CHANGE to the owner for each change", n_changes >= 8, TRUE );
            check( "typed: xyz", text_is( "xyz" ), TRUE );
            check( "MLM_UNDO takes the typed run away at once", SEND( MLM_UNDO, 0, 0 ), TRUE );
            check( "  the text before", text_is( "" ), TRUE );
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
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
    WinRegisterClass( hab, "MleTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "MleTest", "PM MLE Test", 0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 300, 400, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    mle = WinCreateWindow( client, WC_MLE, "", WS_VISIBLE | MLS_BORDER, 10, 10, 370, 150, client, HWND_TOP,
                           ID_MLE, NULL, NULL );
    check( "the MLE made", mle != NULLHANDLE, TRUE );
    message_checks();
    transfer_checks();
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    p = append_str( line, "pm_mle_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
