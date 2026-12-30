/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_menus_test.c - menus a program builds and works itself (ADR-0249,
 * round 7c):
 *
 *   - a menu put into another as an item's submenu is that submenu from then
 *     on; one that is taken out (MM_REMOVEITEM) lives on, one that is
 *     deleted does not; one without items is a submenu all the same;
 *   - WinLoadMenu without the resource;
 *   - an item of the menu bar without a submenu is a command, by the mouse
 *     and by Alt with its letter; a disabled one does not open;
 *   - an empty submenu is filled at WM_INITMENU, before it opens;
 *   - what is selected is told whoever selected it, the pointer, the keys or
 *     WinPopupMenu's menu, and MM_ENDMENUMODE / MM_SELECTITEM act on each;
 *   - the client hears nothing of the pointer's work with the menu.
 *
 * The integration test clicks and types (MENUS_STEPS). Each check is written
 * to stdout as "pm_menus_test: <name>: ok" or "...: FAIL got <value> want
 * <value>", followed by "pm_menus_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_ERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define ID_FILE   100
#define ID_NEW    101
#define ID_MORE   110
#define ID_DEEP   111
#define ID_FILL   200
#define ID_FILLED 201
#define ID_GO     300
#define ID_OFF    400
#define ID_OFF1   401
#define ID_POPUP  500
#define ID_RED    501
#define ID_BLUE   502

#define TIMER_LOOK 1
#define DEEP( id )  MPFROM2SHORT( id, TRUE )

static HAB    hab;
static HWND   frame, client, bar, popup;
static int    n_checks, n_passed;

static int    commands, last_command, last_source, by_pointer;
static int    presses, inits, last_init, ends, last_end, files, popup_step;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_menus_test: %s: ok\n", name );
    } else {
        printf( "pm_menus_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

static LONG error( void )
{
    return( (LONG)ERRORIDERROR( WinGetLastError( hab ) ) );
}

/* An answer that is an item's identity, position or a count. */
static LONG ask( HWND menu, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    return( (SHORT)SHORT1FROMMR( WinSendMsg( menu, msg, mp1, mp2 ) ) );
}

static LONG insert( HWND menu, USHORT id, USHORT style, USHORT attr, HWND sub, const char *text )
{
    MENUITEM mi;

    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = style;
    mi.afAttribute = attr;
    mi.id = id;
    mi.hwndSubMenu = sub;
    return( ask( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( (PSZ)text ) ) );
}

static HWND submenu( HWND menu, USHORT id )
{
    MENUITEM mi;

    memset( &mi, 0, sizeof( mi ) );
    WinSendMsg( menu, MM_QUERYITEM, DEEP( id ), MPFROMP( &mi ) );
    return( mi.hwndSubMenu );
}

static HWND new_menu( HWND parent )
{
    return( WinCreateMenu( parent, NULL ) );
}

/* The checks no user is needed for. */
static void building( void )
{
    HWND file, more, off;

    equal( "WinLoadMenu without the resource", WinLoadMenu( frame, NULLHANDLE, 7777 ) == NULLHANDLE, TRUE );
    equal( "is PMERR_RESOURCE_NOT_FOUND", error(), PMERR_RESOURCE_NOT_FOUND );
    equal( "an identity past 16 bits", WinLoadMenu( frame, NULLHANDLE, 0x12345 ) == NULLHANDLE, TRUE );
    equal( "is the same", error(), PMERR_RESOURCE_NOT_FOUND );

    bar = new_menu( frame );
    file = new_menu( HWND_OBJECT );
    more = new_menu( HWND_OBJECT );
    off = new_menu( HWND_OBJECT );
    equal( "menus", bar && file && more && off, TRUE );
    /* From the top down: each is filled after it went into the other. */
    equal( "File", insert( bar, ID_FILE, MIS_TEXT | MIS_SUBMENU, 0, file, "~File" ), 0 );
    equal( "New", insert( file, ID_NEW, MIS_TEXT, 0, NULLHANDLE, "~New\bCtrl+N" ), 0 );
    equal( "More", insert( file, ID_MORE, MIS_TEXT | MIS_SUBMENU, 0, more, "~More" ), 1 );
    equal( "Deep", insert( more, ID_DEEP, MIS_TEXT, 0, NULLHANDLE, "~Deep" ), 0 );
    equal( "Fill", insert( bar, ID_FILL, MIS_TEXT | MIS_SUBMENU, 0, NULLHANDLE, "F~ill" ), 1 );
    equal( "Go", insert( bar, ID_GO, MIS_TEXT, 0, NULLHANDLE, "~Go!" ), 2 );
    insert( off, ID_OFF1, MIS_TEXT, 0, NULLHANDLE, "Never" );
    equal( "Off", insert( bar, ID_OFF, MIS_TEXT | MIS_SUBMENU, MIA_DISABLED, off, "~Off" ), 3 );
    equal( "no such submenu", insert( bar, 999, MIS_TEXT | MIS_SUBMENU, 0, frame, "x" ), MIT_ERROR );

    equal( "found from the bar", ask( bar, MM_ITEMPOSITIONFROMID, DEEP( ID_DEEP ), 0 ), 0 );
    equal( "the submenu is the menu given", submenu( bar, ID_FILE ) == file, TRUE );
    equal( "and the one in it", submenu( bar, ID_MORE ) == more, TRUE );
    equal( "an empty submenu is one", submenu( bar, ID_FILL ) != NULLHANDLE, TRUE );

    /* Taken out and put in again. */
    equal( "File taken out", ask( bar, MM_REMOVEITEM, DEEP( ID_FILE ), 0 ), 3 );
    equal( "it is a window still", WinIsWindow( hab, file ), TRUE );
    equal( "with its items", ask( file, MM_QUERYITEMCOUNT, 0, 0 ), 2 );
    equal( "and theirs", ask( more, MM_QUERYITEMCOUNT, 0, 0 ), 1 );
    equal( "File again", insert( bar, ID_FILE, MIS_TEXT | MIS_SUBMENU, 0, file, "~File" ), 3 );
    equal( "with what was in it", ask( bar, MM_ITEMPOSITIONFROMID, DEEP( ID_DEEP ), 0 ), 0 );
    /* Deleted with its submenu. */
    equal( "More deleted", ask( bar, MM_DELETEITEM, DEEP( ID_MORE ), 0 ), 4 );
    equal( "its menu is gone", WinIsWindow( hab, more ), FALSE );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );

    popup = new_menu( HWND_OBJECT );
    WinSetWindowUShort( popup, QWS_ID, ID_POPUP );
    insert( popup, ID_RED, MIS_TEXT, 0, NULLHANDLE, "Red" );
    insert( popup, ID_BLUE, MIS_TEXT, 0, NULLHANDLE, "Blue" );
    equal( "nothing selected", ask( bar, MM_QUERYSELITEMID, DEEP( 0 ), 0 ), MIT_NONE );
}

static void expect_command( const char *what, int count, int command, int pointer )
{
    char name[80];

    sprintf( name, "%s: one more command", what );
    equal( name, commands, count );
    sprintf( name, "%s: its identity", what );
    equal( name, last_command, command );
    sprintf( name, "%s: from a menu", what );
    equal( name, last_source, CMDSRC_MENU );
    sprintf( name, "%s: by the pointer", what );
    equal( name, by_pointer, pointer );
}

/* A menu has been open for a while. */
static void look( void )
{
    WinStopTimer( hab, client, TIMER_LOOK );
    if( popup_step ) {
        if( popup_step == 1 ) {
            equal( "a new pop-up menu: nothing selected", ask( popup, MM_QUERYSELITEMID, DEEP( 0 ), 0 ), MIT_NONE );
            equal( "select Blue in it", ask( popup, MM_SELECTITEM, DEEP( ID_BLUE ), 0 ), TRUE );
            popup_step = 2;
            WinStartTimer( hab, client, TIMER_LOOK, 300 );
        } else {
            equal( "Blue is selected", ask( popup, MM_QUERYSELITEMID, DEEP( 0 ), 0 ), ID_BLUE );
            equal( "and says so", ask( popup, MM_QUERYITEMATTR, DEEP( ID_BLUE ), MPFROMSHORT( MIA_HILITED ) ) != 0, TRUE );
            ends = 0;
            popup_step = 3;
            WinSendMsg( popup, MM_ENDMENUMODE, MPFROMSHORT( TRUE ), 0 );
        }
        return;
    }
    /* File, opened by the pointer. */
    equal( "the pointer's pull-down: File is selected", ask( bar, MM_QUERYSELITEMID, 0, 0 ), ID_FILE );
    equal( "File says so", ask( bar, MM_QUERYITEMATTR, MPFROMSHORT( ID_FILE ), MPFROMSHORT( MIA_HILITED ) ) != 0, TRUE );
    ends = 0;
    WinSendMsg( bar, MM_ENDMENUMODE, MPFROMSHORT( TRUE ), 0 );
    equal( "MM_ENDMENUMODE closes it", ask( bar, MM_QUERYSELITEMID, 0, 0 ), MIT_NONE );
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS   hps;
    RECTL rcl;

    switch( msg ) {
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    case WM_BUTTON1DOWN:
        presses++;
        break;
    case WM_INITMENU:
        inits++;
        last_init = SHORT1FROMMP( mp1 );
        if( last_init == ID_FILL && ask( HWNDFROMMP( mp2 ), MM_ITEMPOSITIONFROMID, DEEP( ID_FILLED ), 0 ) == MIT_NONE ) {
            equal( "filled as it opens", insert( submenu( bar, ID_FILL ), ID_FILLED, MIS_TEXT, 0, NULLHANDLE, "~Filled" ), 0 );
        }
        /* The third time File opens, the timer looks at it. */
        if( last_init == ID_FILE && ++files == 3 ) WinStartTimer( hab, client, TIMER_LOOK, 300 );
        return( 0 );
    case WM_MENUEND:
        ends++;
        last_end = SHORT1FROMMP( mp1 );
        if( popup_step == 3 && last_end == ID_POPUP ) {
            equal( "MM_ENDMENUMODE closes the pop-up menu", ends, 1 );
            equal( "nothing is selected in it", ask( popup, MM_QUERYSELITEMID, DEEP( 0 ), 0 ), MIT_NONE );
            popup_step = 4;
        }
        return( 0 );
    case WM_TIMER:
        look();
        return( 0 );
    case WM_BUTTON2DOWN:
        popup_step = 1;
        equal( "WinPopupMenu", WinPopupMenu( hwnd, hwnd, popup, 200, 200, 0, PU_KEYBOARD | PU_MOUSEBUTTON1 ), TRUE );
        WinStartTimer( hab, client, TIMER_LOOK, 300 );
        return( (MRESULT)TRUE );
    case WM_COMMAND:
        commands++;
        last_command = SHORT1FROMMP( mp1 );
        last_source = SHORT1FROMMP( mp2 );
        by_pointer = SHORT2FROMMP( mp2 );
        switch( commands ) {
        case 1:
            expect_command( "a click on Go", 1, ID_GO, TRUE );
            equal( "it told WM_INITMENU first", inits > 0, TRUE );
            break;
        case 2:
            expect_command( "the row put in as it opened", 2, ID_FILLED, TRUE );
            break;
        case 3:
            expect_command( "Alt+G", 3, ID_GO, FALSE );
            break;
        case 4:
            expect_command( "Alt+F, Enter", 4, ID_NEW, FALSE );
            break;
        case 5:
            expect_command( "a click on File, Down, Enter", 5, ID_NEW, FALSE );
            break;
        }
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    static CHAR cls[] = "MenusClient";
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST | FCF_SHELLPOSITION;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)cls, (PFNWP)client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)cls, (PSZ)"Menus", 0, NULLHANDLE, 1, &client );
    building();
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    equal( "all commands came", commands, 5 );
    equal( "the pop-up menu's part ran", popup_step, 4 );
    equal( "the client heard no press on the menu", presses, 0 );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_menus_test: done %d/%d\n", n_passed, n_checks );
    return( n_passed == n_checks ? 0 : 1 );
}
