/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_cascade_test.c - menu cascades more than one level deep
 *
 * Tools holds Level 1, which holds Level 2 (Deep, Other) and Mid. A GUI
 * script drives it:
 *
 *   F10, Down, Right, Right, Down, Enter  -> Tools / Level 1 / Level 2 /
 *                                            Other (WM_COMMAND 701)
 *   F10, Down, Right, Right, Left, Down, Enter
 *                                         -> Left closes Level 2 only:
 *                                            Level 1 / Mid (WM_COMMAND 611)
 *   click Tools, pointer over Level 1, then over Level 2, click Deep
 *                                         -> the cascades open as the
 *                                            pointer rests on their rows:
 *                                            WM_COMMAND 700, by the pointer
 *
 * WM_INITMENU comes for Level 1 and Level 2 before each opens. Each check
 * is written to stdout:
 *
 *   pm_cascade_test: <name>: ok
 *   pm_cascade_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_cascade_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_cascade_test.h"

#define MAX_LOG 8

static int   n_checks = 0, n_passed = 0;
static ULONG commands[MAX_LOG];
static int   n_commands = 0, pointer_sources = 0;
static int   init_level1 = 0, init_level2 = 0;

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
    char *p = append_str( line, "pm_cascade_test: " );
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
    case WM_INITMENU:
        if( SHORT1FROMMP( mp1 ) == IDM_LEVEL1 ) init_level1++;
        if( SHORT1FROMMP( mp1 ) == IDM_LEVEL2 ) init_level2++;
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
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    HWND  frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_MENU | FCF_BORDER;
    char  line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "CascadeTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "CascadeTest",
                                "PM Cascade Test", WS_VISIBLE, NULLHANDLE, ID_MAIN, &client );
    check( "the frame has a menu bar", WinWindowFromID( frame, FID_MENU ) != NULLHANDLE, TRUE );
    WinSetFocus( HWND_DESKTOP, client );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    check( "three commands chosen", n_commands, 3 );
    check( "  Other, two levels deep, by keyboard", commands[0], IDM_OTHER );
    check( "  Mid after Left closed Level 2", commands[1], IDM_MID );
    check( "  Deep, opened by hovering, clicked", commands[2], IDM_DEEP );
    check( "  one by the pointer", pointer_sources, 1 );
    check( "WM_INITMENU for Level 1 before each opening", init_level1, 3 );
    check( "WM_INITMENU for Level 2 before each opening", init_level2, 3 );

    p = append_str( line, "pm_cascade_test: done " );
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
