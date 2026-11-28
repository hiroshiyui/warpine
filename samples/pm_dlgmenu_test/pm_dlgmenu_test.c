/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_dlgmenu_test.c - a menu bar in a dialog under Warpine
 *
 * The usual way to give an OS/2 dialog a menu: in WM_INITDLG, WinLoadMenu
 * with the dialog as the frame makes the menu its FID_MENU child, and
 * WM_UPDATEFRAME(FCF_MENU) shows it. main() places the dialog at a known
 * spot (100, 300), 300 x 200, so the integration test can click its menu:
 *
 *   click File, click Choose  -> WM_COMMAND IDM_CHOOSE to the dialog
 *   F10, Enter, Enter         -> the same from the keyboard (menu mode)
 *   click File, click Close   -> WM_COMMAND IDM_CLOSE: the dialog ends
 *
 * WinSetOwner of the menu to the dialog is checked too. Each check is
 * written to stdout as "pm_dlgmenu_test: <name>: ok" or "... FAIL ...".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_dlgmenu_test.h"

static int  n_checks = 0, n_passed = 0;
static int  chosen = 0, closed = 0, menu_sources = 0, by_key = 0;
static HWND menu_of_dlg = NULLHANDLE;

static void say( const char *s )
{
    ULONG n;
    DosWrite( 1, (PVOID)s, strlen( s ), &n );
}

static void say_num( LONG v )
{
    char  buf[12];
    int   i = sizeof( buf ) - 1;
    ULONG u = v < 0 ? -v : v;
    buf[i] = '\0';
    do { buf[--i] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    if( v < 0 ) buf[--i] = '-';
    say( buf + i );
}

static void check( const char *what, LONG got, LONG want )
{
    n_checks++;
    say( "pm_dlgmenu_test: " );
    say( what );
    if( got == want ) { n_passed++; say( ": ok\r\n" ); return; }
    say( ": FAIL got " ); say_num( got ); say( " want " ); say_num( want ); say( "\r\n" );
}

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG: {
        SWP  swp;
        HWND menu;
        WinSetWindowPos( hwnd, HWND_TOP, 100, 300, 300, 200, SWP_MOVE | SWP_SIZE );
        menu = WinLoadMenu( hwnd, NULLHANDLE, ID_MENU );
        menu_of_dlg = menu;
        check( "WinLoadMenu with the dialog as frame", menu != NULLHANDLE, TRUE );
        check( "  the menu is its FID_MENU", WinWindowFromID( hwnd, FID_MENU ) == menu, TRUE );
        check( "WinSetOwner of the menu to the dialog", WinSetOwner( menu, hwnd ), TRUE );
        check( "WM_UPDATEFRAME(FCF_MENU) is taken",
               (LONG)WinSendMsg( hwnd, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 ) != 0, TRUE );
        WinQueryWindowPos( menu, &swp );
        check( "  the menu bar has a height", swp.cy > 0, TRUE );
        check( "  it lies inside the dialog's top", swp.y + swp.cy <= 200 && swp.y > 100, TRUE );
        return 0;
    }
    case WM_COMMAND:
        if( SHORT1FROMMP( mp2 ) == CMDSRC_MENU ) menu_sources++;
        if( SHORT1FROMMP( mp2 ) == CMDSRC_MENU && !SHORT2FROMMP( mp2 ) ) by_key++;
        switch( SHORT1FROMMP( mp1 ) ) {
        case IDM_CHOOSE: chosen++; return 0;
        case IDM_CLOSE:  closed++; WinDismissDlg( hwnd, IDM_CLOSE ); return 0;
        }
        break;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG rc;

    rc = WinDlgBox( HWND_DESKTOP, HWND_DESKTOP, DlgProc, NULLHANDLE, ID_DLG, NULL );
    check( "the dialog ended through its menu", rc, IDM_CLOSE );
    check( "Choose was chosen from the dialog's menu, by pointer and key", chosen, 2 );
    check( "Close was chosen too", closed, 1 );
    check( "  all three from the menu", menu_sources, 3 );
    check( "  one of them by the keyboard", by_key, 1 );
    check( "the menu went with the dialog", WinIsWindow( hab, menu_of_dlg ), FALSE );

    say( "pm_dlgmenu_test: done " ); say_num( n_passed ); say( "/" ); say_num( n_checks ); say( "\r\n" );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
