/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_chrome_font_test - fonts of a frame's title bar and menu bar and the
 * colours of a pop-up menu, from presentation parameters: PP_FONTNAMESIZE
 * on the frame (its title bar inherits it) and on its menu, whose items
 * are then laid out in that font (MM_QUERYITEMRECT); then a WinPopupMenu
 * menu with its own PP_MENUBACKGROUNDCOLOR and PP_FONTNAMESIZE, and the
 * title and menu bars growing with a 24-point font. Prints one ok / FAIL line per
 * check, then "pm_chrome_font_test: done <passed>/<total>"; the
 * integration test dumps the screen while the pop-up is open and counts
 * its green pels. */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define POPUP_GREEN  0x0000C000L
#define ID_FILE      100
#define ID_EDIT      101
#define ID_POP1      200
#define ID_POP2      201
#define ID_TIMER     1

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_chrome_font_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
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

static RECTL item_rect( HWND menu, SHORT id )
{
    RECTL r;
    memset( &r, 0, sizeof( r ) );
    WinSendMsg( menu, MM_QUERYITEMRECT, MPFROM2SHORT( id, FALSE ), MPFROMP( &r ) );
    return( r );
}

int main( void )
{
    static char title_font[] = "12.Tms Rmn Bold";
    static char menu_font[] = "10.Courier";
    static char large_font[] = "24.Helv";
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;
    HWND  frame, client, menu, popup, title;
    RECTL before, after;
    ULONG id, rgb;
    char  value[ 64 ];
    QMSG  qmsg;

    WinRegisterClass( hab, "ChromeFont", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "ChromeFont", "Chrome fonts", 0, NULLHANDLE, 1, &client );
    menu = WinCreateMenu( frame, NULL );
    add_item( menu, ID_FILE, "~File" );
    add_item( menu, ID_EDIT, "~Edit" );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 420, 240, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );

    check( "PP_FONTNAMESIZE on the frame",
           WinSetPresParam( frame, PP_FONTNAMESIZE, strlen( title_font ) + 1, title_font ) );
    title = WinWindowFromID( frame, FID_TITLEBAR );
    check( "the title bar inherits it",
           title && WinQueryPresParam( title, PP_FONTNAMESIZE, 0, &id, sizeof( value ), value, 0 ) > 0
           && strcmp( value, title_font ) == 0 );

    before = item_rect( menu, ID_EDIT );
    check( "PP_FONTNAMESIZE on the menu",
           WinSetPresParam( menu, PP_FONTNAMESIZE, strlen( menu_font ) + 1, menu_font ) );
    after = item_rect( menu, ID_EDIT );
    check( "the items laid out in the menu's font",
           after.xLeft != before.xLeft && after.xRight - after.xLeft != before.xRight - before.xLeft );

    popup = WinCreateMenu( client, NULL );
    add_item( popup, ID_POP1, "Green" );
    add_item( popup, ID_POP2, "Pop-up menu" );
    rgb = POPUP_GREEN;
    check( "PP_MENUBACKGROUNDCOLOR on the pop-up",
           WinSetPresParam( popup, PP_MENUBACKGROUNDCOLOR, sizeof( rgb ), &rgb ) );
    check( "PP_FONTNAMESIZE on the pop-up",
           WinSetPresParam( popup, PP_FONTNAMESIZE, strlen( menu_font ) + 1, menu_font ) );
    check( "WinPopupMenu", WinPopupMenu( client, client, popup, 40, 120, ID_POP1,
                                         PU_HCONSTRAIN | PU_VCONSTRAIN | PU_MOUSEBUTTON1 | PU_KEYBOARD ) );

    /* Round seven P5: a pop-up menu's rows grow with a larger font. Two
     * desktop pop-ups of the same items, one in 24.Helv: the menu
     * window's size (as it will be drawn) is taller. */
    {
        HWND plain = WinCreateMenu( HWND_DESKTOP, NULL ), large = WinCreateMenu( HWND_DESKTOP, NULL );
        SWP  a, b;
        add_item( plain, ID_POP1, "One" );
        add_item( plain, ID_POP2, "Two" );
        add_item( large, ID_POP1, "One" );
        add_item( large, ID_POP2, "Two" );
        WinSetPresParam( large, PP_FONTNAMESIZE, strlen( large_font ) + 1, large_font );
        WinQueryWindowPos( plain, &a );
        WinQueryWindowPos( large, &b );
        check( "a pop-up's rows grow with a larger PP_FONTNAMESIZE", a.cy > 0 && b.cy > a.cy + 2 * 8 );
        WinDestroyWindow( plain );
        WinDestroyWindow( large );
    }

    /* Round eight P1: a title bar and a menu bar grow with a larger
     * PP_FONTNAMESIZE, and the client is laid out below them. */
    {
        SWP  ts, ms, cs, fs;
        RECTL ir;
        LONG cy_title = WinQuerySysValue( HWND_DESKTOP, SV_CYTITLEBAR );
        LONG cy_menu = WinQuerySysValue( HWND_DESKTOP, SV_CYMENU );
        WinSetPresParam( title, PP_FONTNAMESIZE, strlen( large_font ) + 1, large_font );
        WinSetPresParam( menu, PP_FONTNAMESIZE, strlen( large_font ) + 1, large_font );
        WinQueryWindowPos( title, &ts );
        WinQueryWindowPos( menu, &ms );
        WinQueryWindowPos( client, &cs );
        WinQueryWindowPos( frame, &fs );
        check( "a 24-point title grows the title bar", ts.cy > cy_title );
        check( "a 24-point menu grows the menu bar", ms.cy > cy_menu );
        check( "the menu bar sits below the title bar", ms.y + ms.cy == ts.y );
        check( "the client sits below the menu bar", cs.y + cs.cy == ms.y && cs.cy > 0 );
        ir = item_rect( menu, ID_FILE );
        check( "a bar item is as high as the bar", ir.yTop - ir.yBottom == ms.cy );
        check( "a frame given a font keeps its size", fs.cx == 420 && fs.cy == 240 );
        /* The title bar then inherits the frame's 12-point font; without
         * it too, the system font's bar. */
        WinRemovePresParam( title, PP_FONTNAMESIZE );
        WinRemovePresParam( frame, PP_FONTNAMESIZE );
        WinQueryWindowPos( title, &ts );
        check( "removing the fonts gives the bar its own height back", ts.cy == cy_title );
    }

    printf( "pm_chrome_font_test: done %d/%d\n", passed, total );
    fflush( stdout );
    /* Shown for the screen dump, then gone. */
    WinStartTimer( hab, client, ID_TIMER, 3000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
