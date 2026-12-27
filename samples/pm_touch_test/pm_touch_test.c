/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_touch_test.c - what a program gets of fingers on the screen (ADR-0240):
 * the mouse it knows. A GUI script gives the fingers (tap, dbltap, hold,
 * holdtaken, swipe, swipe2, holdswipe); the program knows nothing of them.
 *
 *   a tap                             a click where the finger came down
 *   two taps                          a double click
 *   a finger that rests               WM_CONTEXTMENU, unless the host takes it
 *   one that rests, then moves        WM_BEGINDRAG, WM_ENDDRAG (button 2)
 *   one that moves                    a drag with button 1, or
 *     up in a list or a text          that scrolls, and nothing is selected
 *     along a line of a text          its characters selected
 *     across the frame's border       the frame sized
 *   two fingers                       WM_VSCROLL to what is under them
 *   a tap beside a dialog's button    the button
 *
 * The button is tapped last. Each check is written to stdout:
 *
 *   pm_touch_test: <name>: ok
 *   pm_touch_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_touch_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINMLE
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_touch_test.h"

#define LINES 60

static int  n_checks = 0, n_passed = 0;
static HWND frame, client, mle, list, dialog;
static HAB  hab;
/* What the client's own area got. */
static int  downs = 0, ups = 0, doubles = 0, menus = 0, begins = 0, ends = 0, held_moves = 0, scrolls = 0;
static POINTS first_down, last_up;
static LONG width_before = 0;

static void check( const char *what, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_touch_test: %s: ok\n", what );
    } else {
        printf( "pm_touch_test: %s: FAIL got %ld want %ld\n", what, (long)got, (long)want );
    }
    fflush( stdout );
}

static LONG width_of( HWND hwnd )
{
    SWP swp;
    WinQueryWindowPos( hwnd, &swp );
    return swp.cx;
}

static void all_checks( void )
{
    LONG first = (LONG)WinSendMsg( mle, MLM_QUERYFIRSTCHAR, 0, 0 );
    LONG sel   = (LONG)WinSendMsg( mle, MLM_QUERYSEL, MPFROMSHORT( MLFQS_MINSEL ), 0 );
    LONG end   = (LONG)WinSendMsg( mle, MLM_QUERYSEL, MPFROMSHORT( MLFQS_MAXSEL ), 0 );
    LONG picked;

    /* The tap, the double tap's first, and the drag. */
    check( "button 1 went down for the taps and the drag", downs, 3 );
    check( "  and a second time soon after: a double click", doubles, 1 );
    check( "  and up each time", ups, 4 );
    check( "a dragging finger moves the pointer, button 1 held", held_moves > 0, TRUE );
    check( "  and lets go where it lifts", last_up.x - first_down.x, 60 );
    check( "a finger that rests: WM_CONTEXTMENU", menus, 1 );
    check( "one that rests and moves: WM_BEGINDRAG", begins, 1 );
    check( "  WM_ENDDRAG", ends, 1 );
    check( "nothing scrolls where nothing is to scroll", scrolls, 0 );

    check( "a finger moving up in a list box scrolls it",
           (LONG)WinSendMsg( list, LM_QUERYTOPINDEX, 0, 0 ), 4 );
    picked = (LONG)WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 );
    check( "  a tap then chooses one of the items in view", picked > 4 && picked < 20, TRUE );

    check( "one finger, then two, scroll the text 4 and 3 lines",
           (LONG)WinSendMsg( mle, MLM_LINEFROMCHAR, MPFROMLONG( first ), 0 ), 7 );
    check( "a finger moving along a line selects in it", end > sel && end - sel < 20, TRUE );
    check( "a finger moving out across the border sizes the frame", width_of( frame ) > width_before + 40, TRUE );

    printf( "pm_touch_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
}

static MRESULT EXPENTRY DialogProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_COMMAND ) {
        if( SHORT1FROMMP( mp1 ) == ID_BUTTON ) {
            check( "a tap beside the button presses it", TRUE, TRUE );
            all_checks();
            WinPostMsg( client, WM_QUIT, 0, 0 );
        }
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_BUTTON1DOWN:
        downs++;
        first_down.x = SHORT1FROMMP( mp1 );
        first_down.y = SHORT2FROMMP( mp1 );
        break;
    case WM_BUTTON1DBLCLK: doubles++; break;
    case WM_BUTTON1UP:
        ups++;
        last_up.x = SHORT1FROMMP( mp1 );
        last_up.y = SHORT2FROMMP( mp1 );
        break;
    case WM_MOUSEMOVE:
        if( WinGetKeyState( HWND_DESKTOP, VK_BUTTON1 ) & 0x8000 ) held_moves++;
        break;
    case WM_CONTEXTMENU: menus++;  return (MRESULT)TRUE;
    case WM_BEGINDRAG:   begins++; return (MRESULT)TRUE;
    case WM_ENDDRAG:     ends++;   return (MRESULT)TRUE;
    case WM_VSCROLL:
    case WM_HSCROLL:     scrolls++; return 0;
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static char text[LINES * 24];

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;
    int   i;
    char  line[24];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "TouchClient", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "TouchClient", "Touch", 0, NULLHANDLE, ID_FRAME, &client );
    mle  = WinCreateWindow( client, WC_MLE, "", WS_VISIBLE | MLS_BORDER | MLS_VSCROLL, 10, 180, 220, 180,
                            client, HWND_TOP, ID_MLE, NULL, NULL );
    list = WinCreateWindow( client, WC_LISTBOX, "", WS_VISIBLE | LS_NOADJUSTPOS, 250, 180, 200, 180,
                            client, HWND_TOP, ID_LIST, NULL, NULL );
    for( i = 0; i < LINES; i++ ) {
        sprintf( line, "The line number %d\r\n", i );
        strcat( text, line );
        line[strlen( line ) - 2] = '\0';
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
    WinSetWindowText( mle, text );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 500, 400, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    width_before = width_of( frame );
    dialog = WinLoadDlg( HWND_DESKTOP, NULLHANDLE, DialogProc, NULLHANDLE, ID_DIALOG, NULL );
    WinSetWindowPos( dialog, HWND_TOP, 700, 300, 250, 120, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    WinSetWindowPos( WinWindowFromID( dialog, ID_BUTTON ), HWND_TOP, 60, 40, 100, 30, SWP_MOVE | SWP_SIZE );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( dialog );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
