/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_syscolor_test.c - the built-in controls and menus draw in the system
 * colours, and follow WinSetSysColors.
 *
 * A window with a menu bar, a push button, an entry field, a list box
 * with a selected item and a scroll bar. The defaults are checked with
 * WinQuerySysColor; then WinSetSysColors changes SYSCLR_BUTTONMIDDLE,
 * SYSCLR_ENTRYFIELD, SYSCLR_HILITEBACKGROUND, SYSCLR_SCROLLBAR and
 * SYSCLR_MENU. A timer then reads the controls back with GpiQueryPel:
 * each is drawn in its new colour, and the client got WM_SYSCOLORCHANGE.
 * (The menu bar, drawn with the frame, is checked by a golden picture.)
 * Each check is written to stdout:
 *
 *   pm_syscolor_test: <name>: ok
 *   pm_syscolor_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_syscolor_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_syscolor_test.h"

#define NEW_FACE    0x00B0D0B0L   /* a pale green */
#define NEW_FIELD   0x00FFFFC0L   /* a light yellow */
#define NEW_HILITE  0x00800000L   /* a dark red */
#define NEW_SHAFT   0x00707090L   /* a slate */
#define NEW_MENU    0x00C0D0F0L   /* a pale blue */

static int  n_checks = 0, n_passed = 0;
static int  n_changes = 0, ticks = 0;
static HWND button, entry, list, scroll;

static char *append_str( char *p, const char *s )
{
    while( *s ) *p++ = *s++;
    *p = '\0';
    return p;
}

static char *append_hex( char *p, ULONG n )
{
    static const char digits[] = "0123456789ABCDEF";
    int i;
    *p++ = '0'; *p++ = 'x';
    for( i = 28; i >= 0; i -= 4 ) *p++ = digits[( n >> i ) & 0xF];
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
    char *p = append_str( line, "pm_syscolor_test: " );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_hex( p, (ULONG)got );
        p = append_str( p, " want " );
        p = append_hex( p, (ULONG)want );
        append_str( p, "\r\n" );
    }
    n_checks++;
    write_stdout( line );
}

/* The colour of pel (x, y) of window `hwnd` (window coordinates). */
static LONG pel_of( HWND hwnd, LONG x, LONG y )
{
    HPS    hps = WinGetPS( hwnd );
    POINTL pt;
    LONG   rgb;
    pt.x = x;
    pt.y = y;
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    rgb = GpiQueryPel( hps, &pt );
    WinReleasePS( hps );
    return rgb;
}

static void change_colours( void )
{
    LONG table[10];

    check( "default SYSCLR_BUTTONMIDDLE: Warp 3's face", WinQuerySysColor( HWND_DESKTOP, SYSCLR_BUTTONMIDDLE, 0 ), 0xCCCCCC );
    check( "default SYSCLR_MENU: Warp 3's face", WinQuerySysColor( HWND_DESKTOP, SYSCLR_MENU, 0 ), 0xCCCCCC );
    check( "default SYSCLR_ENTRYFIELD: white", WinQuerySysColor( HWND_DESKTOP, SYSCLR_ENTRYFIELD, 0 ), 0xFFFFFF );
    table[0] = SYSCLR_BUTTONMIDDLE;    table[1] = NEW_FACE;
    table[2] = SYSCLR_ENTRYFIELD;      table[3] = NEW_FIELD;
    table[4] = SYSCLR_HILITEBACKGROUND; table[5] = NEW_HILITE;
    table[6] = SYSCLR_SCROLLBAR;       table[7] = NEW_SHAFT;
    table[8] = SYSCLR_MENU;            table[9] = NEW_MENU;
    check( "WinSetSysColors", WinSetSysColors( HWND_DESKTOP, 0, LCOLF_INDRGB, 0, 10, table ), TRUE );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_SYSCOLORCHANGE:
        n_changes++;
        return 0;
    case WM_TIMER:
        if( ++ticks == 2 ) {
            SWP swp;
            check( "WM_SYSCOLORCHANGE to the client", n_changes > 0, TRUE );
            WinQueryWindowPos( button, &swp );
            check( "the push button's face: SYSCLR_BUTTONMIDDLE", pel_of( button, 6, swp.cy / 2 ), NEW_FACE );
            WinQueryWindowPos( entry, &swp );
            check( "the entry field: SYSCLR_ENTRYFIELD", pel_of( entry, swp.cx - 8, swp.cy / 2 ), NEW_FIELD );
            WinQueryWindowPos( list, &swp );
            check( "the selected item: SYSCLR_HILITEBACKGROUND", pel_of( list, swp.cx - 8, swp.cy - 10 ), NEW_HILITE );
            WinQueryWindowPos( scroll, &swp );
            check( "the scroll bar's shaft: SYSCLR_SCROLLBAR", pel_of( scroll, swp.cx / 2, swp.cy / 2 ), NEW_SHAFT );
        } else if( ticks == 8 ) {
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    HWND  frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER | FCF_MENU;
    char  line[64], *p;
    SBCDATA sbc;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "SysColor", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "SysColor", "PM System Colours", 0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 420, 280, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    button = WinCreateWindow( client, WC_BUTTON, "Push", WS_VISIBLE | BS_PUSHBUTTON, 20, 180, 100, 30,
                              client, HWND_TOP, ID_BUTTON, NULL, NULL );
    entry = WinCreateWindow( client, WC_ENTRYFIELD, "Field", WS_VISIBLE | ES_MARGIN, 20, 130, 160, 24,
                             client, HWND_TOP, ID_ENTRY, NULL, NULL );
    list = WinCreateWindow( client, WC_LISTBOX, "", WS_VISIBLE, 210, 40, 150, 170,
                            client, HWND_TOP, ID_LIST, NULL, NULL );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Selected" ) );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Other" ) );
    WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
    memset( &sbc, 0, sizeof( sbc ) );
    sbc.cb = sizeof( sbc );
    sbc.sHilite = 0;
    sbc.posFirst = 0;
    sbc.posLast = 10;
    sbc.posThumb = 0;
    sbc.cVisible = 2;
    sbc.cTotal = 12;
    scroll = WinCreateWindow( client, WC_SCROLLBAR, "", WS_VISIBLE | SBS_VERT | SBS_THUMBSIZE, 375, 40, 18, 170,
                              client, HWND_TOP, ID_SCROLL, &sbc, NULL );
    WinSetFocus( HWND_DESKTOP, list );
    change_colours();
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    p = append_str( line, "pm_syscolor_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
