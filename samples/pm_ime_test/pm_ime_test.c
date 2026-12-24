/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * pm_ime_test — keys through Warpine's input methods (ADR-0215 stage 1).
 *
 * The client holds an entry field, a password (ES_UNREADABLE), a read-only
 * entry field, an MLE, a window of the program's own with a text cursor
 * (WinCreateCursor), which takes WM_CHAR, and a list box. The tests
 * (tests/integration/own_builds.rs) type into them with the test engine
 * (samples/we_test_engine) in use, which turns "nihon" into Japanese. The
 * queue's codepage is 1208, so that the texts are UTF-8.
 *
 * When its window closes, the program writes what each holds:
 *
 *   pm_ime_test: entry [<text>]
 *
 * and so on for password, read-only, mle, own and list (the number of the
 * selected item). F5 in its own window makes the program busy for three
 * seconds.
 *
 * Desktop coordinates (top-left origin) of the middles, the frame at (40,
 * 100) 400 x 400 with a title bar: x 140; entry field 316, password 356,
 * read-only 396, MLE 463, own window 548, list box 623 (its first item 597).
 * Started with an argument, the frame is at x 500 instead: x 600.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#ifndef ES_UNREADABLE
#define ES_UNREADABLE 0x00000080L
#endif

#define ID_ENTRY    10
#define ID_PASSWORD 11
#define ID_READONLY 12
#define ID_MLE      13
#define ID_OWN      14
#define ID_LIST     15
#define TEXT_MAX    200
#define CP_UTF8     1208
#define BUSY_MS     3000

static HAB  hab;
static HWND frame, client, entry, password, readonly, mle, own, list;
static char typed[TEXT_MAX];

static void say( const char *what, const char *text )
{
    char  line[TEXT_MAX + 64];
    ULONG written;
    sprintf( line, "pm_ime_test: %s [%s]\r\n", what, text );
    DosWrite( 1, line, strlen( line ), &written );
}

static void say_window( const char *what, HWND hwnd )
{
    char text[TEXT_MAX];
    text[0] = '\0';
    WinQueryWindowText( hwnd, TEXT_MAX, text );
    say( what, text );
}

/* The program's own text window: what WM_CHAR gives it, a byte at a time. */
static MRESULT EXPENTRY OwnWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_BUTTON1DOWN:
        WinSetFocus( HWND_DESKTOP, hwnd );
        return (MRESULT)TRUE;

    case WM_SETFOCUS:
        if( SHORT1FROMMP( mp2 ) ) {
            WinCreateCursor( hwnd, 4, 4, 2, 20, CURSOR_SOLID, NULL );
            WinShowCursor( hwnd, TRUE );
        } else {
            WinDestroyCursor( hwnd );
        }
        return 0;

    case WM_CHAR: {
        USHORT fs = SHORT1FROMMP( mp1 );
        size_t n = strlen( typed );
        if( fs & KC_KEYUP ) return 0;
        if( ( fs & KC_VIRTUALKEY ) && SHORT2FROMMP( mp2 ) == VK_F5 ) {
            DosSleep( BUSY_MS );
        } else if( ( fs & KC_CHAR ) && ( SHORT1FROMMP( mp2 ) & 0xFF ) >= ' ' && n + 1 < TEXT_MAX ) {
            typed[n] = (char)SHORT1FROMMP( mp2 );
            typed[n + 1] = '\0';
        }
        return (MRESULT)TRUE;
    }

    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &rc );
        WinFillRect( hps, &rc, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CLOSE ) {
        char  item[16];
        SHORT sel = SHORT1FROMMR( WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        say_window( "entry", entry );
        say_window( "password", password );
        say_window( "read-only", readonly );
        say_window( "mle", mle );
        say( "own", typed );
        sprintf( item, "%d", sel );
        say( "list", item );
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    if( msg == WM_PAINT ) {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static HWND control( PSZ class, PSZ text, ULONG style, SHORT y, SHORT cy, USHORT id )
{
    return WinCreateWindow( client, class, text, WS_VISIBLE | style, 20, y, 200, cy, client, HWND_TOP, id, NULL, NULL );
}

int main( int argc, char *argv[] )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;

    (void)argv;
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinSetCp( hmq, CP_UTF8 );
    WinRegisterClass( hab, "ImeTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    WinRegisterClass( hab, "ImeOwn", OwnWndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "ImeTest", "Input methods", 0, NULLHANDLE, 0, &client );
    /* With an argument it stands beside one without. */
    WinSetWindowPos( frame, HWND_TOP, argc > 1 ? 500 : 40, 100, 400, 400, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    entry = control( WC_ENTRYFIELD, "", ES_MARGIN | ES_AUTOSCROLL, 340, 24, ID_ENTRY );
    password = control( WC_ENTRYFIELD, "", ES_MARGIN | ES_AUTOSCROLL | ES_UNREADABLE, 300, 24, ID_PASSWORD );
    readonly = control( WC_ENTRYFIELD, "fixed", ES_MARGIN | ES_AUTOSCROLL | ES_READONLY, 260, 24, ID_READONLY );
    mle = control( WC_MLE, "", MLS_BORDER, 170, 70, ID_MLE );
    own = control( "ImeOwn", "", 0, 100, 40, ID_OWN );
    list = control( WC_LISTBOX, "", 0, 10, 80, ID_LIST );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "apple" ) );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "banana" ) );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "cherry" ) );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
