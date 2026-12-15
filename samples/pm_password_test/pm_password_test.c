/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * pm_password_test — a password field and the host's input method
 * (ADR-0197 addendum 2026-12-16).
 *
 * The client holds a plain entry field, an ES_UNREADABLE one (a password)
 * and a list box. The GUI script clicks each in turn, typing "x" into the
 * first, "abc" into the second and pressing Down twice in the list box,
 * and dumps the desktop after each: beside each dump the session records
 * what the host's input method was told the focused control takes (text,
 * password, text). The password field shows an asterisk for each
 * character (the second dump is held to a golden picture). The program
 * checks:
 *
 *   - the plain field's text is "x" and the password field's is "abc"
 *     (WinQueryWindowText gives the characters, not the asterisks);
 *   - EM_COPY in the password field leaves the clipboard as it was;
 *   - the list box got the keys: Down twice selects its second item.
 *
 * Desktop coordinates (top-left origin) of the controls' middles, the
 * frame at (40, 200) 400 x 300 with a title bar, its client's top-left at
 * (40, 288): plain field (140, 336), password field (140, 376), list box
 * (140, 500) below its items.
 *
 * Each check is written to stdout:
 *
 *   pm_password_test: <name>: ok
 *   pm_password_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_password_test: done <passed>/<total>" once the list box
 * has its selection.
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#ifndef ES_UNREADABLE
#define ES_UNREADABLE 0x00000080L
#endif

#define ID_PLAIN    10
#define ID_PASSWORD 11
#define ID_LIST     12
#define TEXT_MAX    64
#define KEEP_TEXT   "kept on the clipboard"

static HAB  hab;
static HWND frame, client, plain, password, list;
static int  n_checks = 0, n_passed = 0;
static int  plain_done = 0, password_done = 0, list_done = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void report( const char *what, BOOL ok, const char *got, const char *want )
{
    char line[200];
    if( ok ) {
        sprintf( line, "pm_password_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_password_test: %s: FAIL got %s want %s\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static void check_str( const char *what, const char *got, const char *want )
{
    report( what, strcmp( got, want ) == 0, got[0] ? got : "(nothing)", want );
}

/* Put `s` on the clipboard as CF_TEXT. */
static void put_text( const char *s )
{
    PVOID p;
    if( DosAllocSharedMem( &p, NULL, strlen( s ) + 1,
                           PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE ) != NO_ERROR ) return;
    strcpy( (char *)p, s );
    if( !WinOpenClipbrd( hab ) ) return;
    WinEmptyClipbrd( hab );
    WinSetClipbrdData( hab, (ULONG)p, CF_TEXT, CFI_POINTER );
    WinCloseClipbrd( hab );
}

/* The clipboard's CF_TEXT, or "" without it. */
static void clip_text( char *out )
{
    ULONG h;
    out[0] = '\0';
    if( !WinOpenClipbrd( hab ) ) return;
    h = WinQueryClipbrdData( hab, CF_TEXT );
    if( h ) { strncpy( out, (const char *)h, TEXT_MAX - 1 ); out[TEXT_MAX - 1] = '\0'; }
    WinCloseClipbrd( hab );
}

static void control( USHORT id, USHORT code )
{
    char text[TEXT_MAX];

    if( id == ID_PLAIN && code == EN_CHANGE && !plain_done ) {
        WinQueryWindowText( plain, TEXT_MAX, text );
        if( strlen( text ) < 1 ) return;
        plain_done = 1;
        check_str( "the plain field's text", text, "x" );
    } else if( id == ID_PASSWORD && code == EN_CHANGE && !password_done ) {
        WinQueryWindowText( password, TEXT_MAX, text );
        if( strlen( text ) < 3 ) return;
        password_done = 1;
        check_str( "the password field's text is its characters", text, "abc" );
        WinSendMsg( password, EM_SETSEL, MPFROM2SHORT( 0, TEXT_MAX ), 0 );
        WinSendMsg( password, EM_COPY, 0, 0 );
        clip_text( text );
        check_str( "  EM_COPY there leaves the clipboard as it was", text, KEEP_TEXT );
        WinSendMsg( password, EM_SETSEL, MPFROM2SHORT( 3, 3 ), 0 );
    } else if( id == ID_LIST && code == LN_SELECT && !list_done ) {
        SHORT sel = SHORT1FROMMR( WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        char line[64];
        if( sel != 1 ) return;
        list_done = 1;
        WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( sel, TEXT_MAX ), MPFROMP( text ) );
        check_str( "the list box got the keys: Down twice selects its second item", text, "banana" );
        sprintf( line, "pm_password_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_CONTROL:
        control( SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ) );
        return 0;

    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "PwTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "PwTest", "Password field", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    plain = WinCreateWindow( client, WC_ENTRYFIELD, "", WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL,
                             20, 220, 200, 24, client, HWND_TOP, ID_PLAIN, NULL, NULL );
    password = WinCreateWindow( client, WC_ENTRYFIELD, "", WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL | ES_UNREADABLE,
                                20, 180, 200, 24, client, HWND_TOP, ID_PASSWORD, NULL, NULL );
    list = WinCreateWindow( client, WC_LISTBOX, "", WS_VISIBLE,
                            20, 40, 200, 120, client, HWND_TOP, ID_LIST, NULL, NULL );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "apple" ) );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "banana" ) );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "cherry" ) );
    put_text( KEEP_TEXT );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
