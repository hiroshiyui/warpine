/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_popupcascade_test.c - cascades in a pop-up menu (WinPopupMenu)
 *
 * The pop-up menu holds Open, Sort (By name, By size, More: By date) and
 * View (Icon, Tree), View a conditional cascade whose default is Tree
 * (MS_CONDITIONALCASCADE, MM_SETDEFAULTITEMID; PM Reference). The letter
 * p opens it at the client's point (20, 150), Open highlighted. A GUI
 * script drives it:
 *
 *   p, Down, Right, Down, Down, Right, Enter
 *                         -> Sort / More / By date (WM_COMMAND 211)
 *   p, Down, Down, Enter  -> View chooses its default, Tree (302)
 *   p, Down, Down, Right, Enter
 *                         -> Right opens View: Icon (301)
 *   p, Down, Right, Esc, Esc, p, Enter
 *                         -> Esc closes the cascade, then the menu;
 *                            then Open (100)
 *   p, pointer over Sort, then over By size, click
 *                         -> the cascade opens under the pointer:
 *                            By size (202), by the pointer
 *   q, a button-2 click on Open
 *                         -> a menu worked with button 2 (PU_MOUSEBUTTON2):
 *                            Open (100), by the pointer
 *
 * The owner gets WM_INITMENU before each opening (and checks By name
 * there) and as each cascade opens, WM_MENUSELECT as the highlight moves and for each choice, and
 * WM_MENUEND as the menu closes.
 *
 * Each check is written to stdout:
 *
 *   pm_popupcascade_test: <name>: ok
 *   pm_popupcascade_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_popupcascade_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_popupcascade_test.h"

#define MAX_LOG 8

static int   n_checks = 0, n_passed = 0;
static ULONG commands[MAX_LOG];
static int   n_commands = 0, pointer_sources = 0;
static int   n_init = 0, n_cascade_init = 0, n_end = 0, n_select = 0, n_chosen = 0, init_menu_ok = 1;
static HWND  popup = NULLHANDLE;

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
    char *p = append_str( line, "pm_popupcascade_test: " );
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
    case WM_COMMAND:
        if( n_commands < MAX_LOG ) commands[n_commands++] = SHORT1FROMMP( mp1 );
        if( SHORT1FROMMP( mp2 ) == CMDSRC_MENU && SHORT2FROMMP( mp2 ) == TRUE ) pointer_sources++;
        return 0;
    /* The pop-up menu's notifications: WM_INITMENU before it shows (it
     * checks By name, which the menu then shows), WM_MENUSELECT as the
     * highlight moves (TRUE for the choice: WinDefWindowProc answers
     * TRUE, so the command is posted), WM_MENUEND when it closes. */
    case WM_INITMENU:
        n_init++;
        if( SHORT1FROMMP( mp1 ) == IDM_SORT || SHORT1FROMMP( mp1 ) == IDM_MORE || SHORT1FROMMP( mp1 ) == IDM_VIEW )
            n_cascade_init++;
        if( (HWND)mp2 != popup ) init_menu_ok = 0;
        WinSendMsg( popup, MM_SETITEMATTR, MPFROM2SHORT( IDM_NAME, TRUE ), MPFROM2SHORT( MIA_CHECKED, MIA_CHECKED ) );
        return 0;
    case WM_MENUSELECT:
        if( SHORT2FROMMP( mp1 ) ) n_chosen++; else n_select++;
        break;
    case WM_MENUEND:
        n_end++;
        return 0;
    case WM_CHAR:
        if( !( SHORT1FROMMP( mp1 ) & KC_KEYUP ) && ( SHORT1FROMMP( mp1 ) & KC_CHAR )
            && SHORT1FROMMP( mp2 ) == 'p' ) {
            WinPopupMenu( hwnd, hwnd, popup, 20, 150, IDM_OPEN,
                          PU_SELECTITEM | PU_KEYBOARD | PU_MOUSEBUTTON1 );
            return (MRESULT)TRUE;
        }
        /* q: the same menu, worked with mouse button 2 (PU_MOUSEBUTTON2). */
        if( !( SHORT1FROMMP( mp1 ) & KC_KEYUP ) && ( SHORT1FROMMP( mp1 ) & KC_CHAR )
            && SHORT1FROMMP( mp2 ) == 'q' ) {
            WinPopupMenu( hwnd, hwnd, popup, 20, 150, IDM_OPEN, PU_SELECTITEM | PU_KEYBOARD | PU_MOUSEBUTTON2 );
            return (MRESULT)TRUE;
        }
        break;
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
    HAB      hab;
    HMQ      hmq;
    QMSG     qmsg;
    HWND     frame, client;
    MENUITEM mi;
    ULONG    flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_BORDER;
    char     line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "PopupCascadeTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "PopupCascadeTest",
                                "PM Pop-up Cascade Test", WS_VISIBLE, NULLHANDLE, ID_MAIN, &client );
    popup = WinLoadMenu( HWND_OBJECT, NULLHANDLE, ID_POPUP );
    check( "the pop-up menu loads", popup != NULLHANDLE, TRUE );
    check( "View has a submenu",
           (LONG)WinSendMsg( popup, MM_QUERYITEM, MPFROM2SHORT( IDM_VIEW, TRUE ), MPFROMP( &mi ) ), TRUE );
    WinSetWindowBits( mi.hwndSubMenu, QWL_STYLE, MS_CONDITIONALCASCADE, MS_CONDITIONALCASCADE );
    check( "Tree is View's default",
           (LONG)WinSendMsg( mi.hwndSubMenu, MM_SETDEFAULTITEMID, MPFROMLONG( IDM_TREE ), 0 ), TRUE );
    WinSetFocus( HWND_DESKTOP, client );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    check( "six commands chosen", n_commands, 6 );
    check( "  By date, two cascades deep, by keyboard", commands[0], IDM_DATE );
    check( "  View chose its default, Tree", commands[1], IDM_TREE );
    check( "  Right opened View: Icon", commands[2], IDM_ICON );
    check( "  Open, after Esc closed the cascade and the menu", commands[3], IDM_OPEN );
    check( "  By size, opened by the pointer, clicked", commands[4], IDM_SIZE );
    check( "  Open, by mouse button 2 (PU_MOUSEBUTTON2)", commands[5], IDM_OPEN );
    check( "  two by the pointer", pointer_sources, 2 );
    check( "WM_INITMENU before each of the seven openings", n_init - n_cascade_init, 7 );
    check( "WM_INITMENU as each of five cascades opened", n_cascade_init, 5 );
    check( "  with the menu's handle", init_menu_ok, 1 );
    check( "WM_MENUSELECT with TRUE for each choice", n_chosen, 6 );
    check( "WM_MENUSELECT as the highlight moved", n_select > 5, TRUE );
    check( "WM_MENUEND when each closed", n_end, 7 );

    p = append_str( line, "pm_popupcascade_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyWindow( popup );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
