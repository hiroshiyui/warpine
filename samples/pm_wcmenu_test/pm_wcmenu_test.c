/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_wcmenu_test - a menu made by WinCreateWindow( WC_MENU ): its pCtlData
 * is a menu template (PM Reference, WinCreateWindow's remarks), NULL an
 * empty menu. As FID_MENU, WM_UPDATEFRAME( FCF_MENU ) makes it the frame's
 * menu bar, which F10 Enter (scripted) chooses from. Prints one ok / FAIL
 * line per check, then "pm_wcmenu_test: done <passed>/<total>". */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define ID_FILE      100
#define ID_EDIT      101
#define ID_EMPTY     200
#define ID_TIMEOUT   1
#define TIMEOUT_MS   8000

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_wcmenu_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

static void finish( HWND hwnd )
{
    printf( "pm_wcmenu_test: done %d/%d\n", passed, total );
    fflush( stdout );
    WinPostMsg( hwnd, WM_QUIT, 0, 0 );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_COMMAND:
        check( "F10 Enter chooses the bar's first item",
               SHORT1FROMMP( mp1 ) == ID_FILE && SHORT1FROMMP( mp2 ) == CMDSRC_MENU );
        finish( hwnd );
        return( 0 );
    case WM_TIMER:
        check( "a command from the menu bar", 0 );
        finish( hwnd );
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

/* A binary menu template: cb, version, codepage, offset of the items,
 * their count; then each item's afStyle, afAttribute, id and text. */
static ULONG put_word( BYTE *p, ULONG at, USHORT v )
{
    p[at] = (BYTE)( v & 0xFF );
    p[at + 1] = (BYTE)( v >> 8 );
    return( at + 2 );
}

static ULONG put_item( BYTE *p, ULONG at, USHORT id, const char *text )
{
    at = put_word( p, at, MIS_TEXT );
    at = put_word( p, at, 0 );
    at = put_word( p, at, id );
    strcpy( (char *)p + at, text );
    return( at + strlen( text ) + 1 );
}

static BYTE template[ 64 ];

static void build_template( void )
{
    ULONG at = 10;
    memset( template, 0, sizeof( template ) );
    at = put_item( template, at, ID_FILE, "~File" );
    at = put_item( template, at, ID_EDIT, "~Edit" );
    put_word( template, 0, (USHORT)at );   /* cb */
    put_word( template, 2, 0 );            /* version */
    put_word( template, 4, 437 );          /* codepage */
    put_word( template, 6, 10 );           /* the items' offset */
    put_word( template, 8, 2 );            /* their count */
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND  frame, client, menu, empty;
    RECTL before, after;
    char  text[ 32 ], cls[ 16 ];
    MENUITEM mi;
    QMSG  qmsg;

    WinRegisterClass( hab, "WcMenu", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "WcMenu", "WC_MENU", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 420, 240, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinQueryWindowRect( client, &before );

    build_template();
    menu = WinCreateWindow( frame, WC_MENU, NULL, MS_ACTIONBAR, 0, 0, 0, 0,
                            frame, HWND_TOP, FID_MENU, template, NULL );
    check( "WinCreateWindow( WC_MENU ) makes a window", menu != NULLHANDLE );
    cls[ 0 ] = '\0';
    WinQueryClassName( menu, sizeof( cls ), cls );
    check( "its class is #4 (WC_MENU)", strcmp( cls, "#4" ) == 0 );
    check( "the template's two items",
           SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMCOUNT, 0, 0 ) ) == 2 );
    text[ 0 ] = '\0';
    WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( ID_EDIT, sizeof( text ) ), MPFROMP( text ) );
    check( "the second item's text", strcmp( text, "~Edit" ) == 0 );

    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );
    check( "WM_UPDATEFRAME( FCF_MENU ) makes it the menu bar",
           WinWindowFromID( frame, FID_MENU ) == menu );
    WinQueryWindowRect( client, &after );
    check( "the client gives the bar room", after.yTop < before.yTop );

    empty = WinCreateWindow( frame, WC_MENU, NULL, 0, 0, 0, 0, 0,
                             frame, HWND_TOP, ID_EMPTY, NULL, NULL );
    check( "a NULL template makes an empty menu",
           empty != NULLHANDLE && SHORT1FROMMR( WinSendMsg( empty, MM_QUERYITEMCOUNT, 0, 0 ) ) == 0 );
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = ID_FILE;
    WinSendMsg( empty, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "~New" ) );
    check( "MM_INSERTITEM fills it",
           SHORT1FROMMR( WinSendMsg( empty, MM_QUERYITEMCOUNT, 0, 0 ) ) == 1 );
    WinDestroyWindow( empty );
    check( "the bar stays the frame's", WinWindowFromID( frame, FID_MENU ) == menu );

    WinStartTimer( hab, client, ID_TIMEOUT, TIMEOUT_MS );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
