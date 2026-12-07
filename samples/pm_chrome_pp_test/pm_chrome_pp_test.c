/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_chrome_pp_test - presentation parameters of a frame's title bar and
 * menu bar: PP_ACTIVETEXTBGNDCOLOR / PP_ACTIVETEXTFGNDCOLOR set on the
 * frame (its title bar inherits them) and PP_MENUBACKGROUNDCOLOR /
 * PP_MENUFOREGROUNDCOLOR on its menu. Prints one ok / FAIL line per check,
 * then "pm_chrome_pp_test: done <passed>/<total>"; the integration test
 * dumps the screen and counts the title bar's green and the menu bar's
 * blue pels. */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define TITLE_GREEN  0x0000C000L  /* the active title bar's face */
#define TITLE_TEXT   0x00FFFF00L
#define MENU_BLUE    0x000000C0L  /* the menu bar's face */
#define MENU_TEXT    0x00FFFFFFL
#define ID_FILE      100
#define ID_EDIT      101
#define ID_TIMER     1

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_chrome_pp_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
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

static void add_item( HWND menu, SHORT id, PSZ text )
{
    MENUITEM mi;
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = id;
    WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( text ) );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;
    HWND  frame, client, menu, title;
    ULONG rgb, id;
    QMSG  qmsg;

    WinRegisterClass( hab, "ChromePP", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "ChromePP", "Chrome colours", 0, NULLHANDLE, 1, &client );
    menu = WinCreateMenu( frame, NULL );
    add_item( menu, ID_FILE, "~File" );
    add_item( menu, ID_EDIT, "~Edit" );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );

    rgb = TITLE_GREEN;
    check( "PP_ACTIVETEXTBGNDCOLOR on the frame", WinSetPresParam( frame, PP_ACTIVETEXTBGNDCOLOR, sizeof( rgb ), &rgb ) );
    rgb = TITLE_TEXT;
    check( "PP_ACTIVETEXTFGNDCOLOR on the frame", WinSetPresParam( frame, PP_ACTIVETEXTFGNDCOLOR, sizeof( rgb ), &rgb ) );
    rgb = MENU_BLUE;
    check( "PP_MENUBACKGROUNDCOLOR on the menu", WinSetPresParam( menu, PP_MENUBACKGROUNDCOLOR, sizeof( rgb ), &rgb ) );
    rgb = MENU_TEXT;
    check( "PP_MENUFOREGROUNDCOLOR on the menu", WinSetPresParam( menu, PP_MENUFOREGROUNDCOLOR, sizeof( rgb ), &rgb ) );

    title = WinWindowFromID( frame, FID_TITLEBAR );
    rgb = 0;
    check( "the title bar inherits the frame's",
           title && WinQueryPresParam( title, PP_ACTIVETEXTBGNDCOLOR, 0, &id, sizeof( rgb ), &rgb, 0 ) == sizeof( rgb )
           && rgb == TITLE_GREEN );
    rgb = 0;
    check( "the menu's own", WinQueryPresParam( menu, PP_MENUBACKGROUNDCOLOR, 0, &id, sizeof( rgb ), &rgb, QPF_NOINHERIT )
                             == sizeof( rgb ) && rgb == MENU_BLUE );

    WinSetWindowPos( frame, HWND_TOP, 100, 200, 420, 240, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    printf( "pm_chrome_pp_test: done %d/%d\n", passed, total );
    fflush( stdout );
    /* Shown for the screen dump, then gone. */
    WinStartTimer( hab, client, ID_TIMER, 3000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
