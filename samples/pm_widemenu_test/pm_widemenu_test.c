/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_widemenu_test.c - pull-downs as wide as their items under Warpine
 * (PM Reference: WM_MEASUREITEM in menu controls, "the height and width
 * of an item"; OWNERITEM)
 *
 * A frame at desktop (100, 200), 400 x 300, with a menu bar made in code:
 * "Wide" opens a pull-down of a long text item ("A long item that needs
 * more room", key text "Ctrl+Shift+W", id 101), a short one ("Short", 102)
 * and an MIS_OWNERDRAW item (103) its owner measures 260 pels wide and 20
 * high and draws as a teal bar. The pull-down takes the widest.
 *
 * The integration test opens "Wide" with F10 and Enter, dumps the picture,
 * clicks the long item far to the right of where a 120-pel pull-down ends
 * (choosing it), and closes with Alt+F4.
 *
 * Each check is written to stdout:
 *
 *   pm_widemenu_test: <name>: ok
 *   pm_widemenu_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_widemenu_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <string.h>

#define ID_WIDE  100
#define ID_LONG  101
#define ID_SHORT 102
#define ID_OWNER 103

static HWND frame, client;
static int  n_checks = 0;
static int  n_passed = 0;
static int  n_measure = 0, n_draw = 0, chose_long = 0;
static LONG drawn_w = 0;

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
    char  line[160];
    char *p = append_str( append_str( line, "pm_widemenu_test: " ), what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_long( append_str( p, ": FAIL got " ), got );
        append_str( append_long( append_str( p, " want " ), want ), "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* The frame's menu bar, made with MM_INSERTITEM. */
static void make_menu( void )
{
    HWND     bar = WinCreateWindow( frame, WC_MENU, "", MS_ACTIONBAR, 0, 0, 0, 0, frame, HWND_TOP,
                                    FID_MENU, NULL, NULL );
    HWND     pull = WinCreateWindow( HWND_OBJECT, WC_MENU, "", 0, 0, 0, 0, 0, frame, HWND_TOP, ID_WIDE, NULL, NULL );
    MENUITEM mi;

    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = ID_LONG;
    WinSendMsg( pull, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "A long item that needs more room\tCtrl+Shift+W" ) );
    mi.id = ID_SHORT;
    WinSendMsg( pull, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "~Short" ) );
    mi.afStyle = MIS_OWNERDRAW;
    mi.id = ID_OWNER;
    WinSendMsg( pull, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "" ) );
    mi.afStyle = MIS_TEXT | MIS_SUBMENU;
    mi.id = ID_WIDE;
    mi.hwndSubMenu = pull;
    WinSendMsg( bar, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( "~Wide" ) );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    case WM_MEASUREITEM: {
        POWNERITEM oi = (POWNERITEM)mp2;
        n_measure++;
        oi->rclItem.xRight = 260;
        oi->rclItem.yTop = 20;
        return MRFROMSHORT( 20 );
    }
    case WM_DRAWITEM: {
        POWNERITEM oi = (POWNERITEM)mp2;
        n_draw++;
        drawn_w = oi->rclItem.xRight - oi->rclItem.xLeft;
        WinFillRect( oi->hps, &oi->rclItem, CLR_DARKCYAN );
        return (MRESULT)TRUE;
    }
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == ID_LONG ) chose_long++;
        return 0;
    case WM_CLOSE:
        check( "the owner measured its item", n_measure > 0, TRUE );
        check( "the owner drew it", n_draw > 0, TRUE );
        check( "... as wide as it measured", drawn_w >= 260, TRUE );
        check( "a click past 120 pels chose the long item", chose_long, 1 );
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    WinRegisterClass( hab, "WideMenuTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "WideMenuTest", "Wide menu", WS_VISIBLE,
                                NULLHANDLE, 0, &client );
    make_menu();
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_widemenu_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
