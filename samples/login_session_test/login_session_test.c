/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * login_session_test.c - a program of a Warpine login session (ADR-0206)
 *
 * `warpine --login-session login_session_test.exe W H` sizes the desktop
 * from the display before the program starts: the screen it sees must be
 * W x H pels, and a frame maximized on it must fill that screen.
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int passed, total;

static void check( const char *name, BOOL ok )
{
    char  line[160];
    ULONG written;
    total++;
    if( ok ) passed++;
    snprintf( line, sizeof( line ), "login_session_test: %s: %s\r\n", name, ok ? "ok" : "FAIL" );
    DosWrite( 1, line, strlen( line ), &written );
}

int main( int argc, char **argv )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    LONG  w = argc > 2 ? atol( argv[1] ) : 0, h = argc > 2 ? atol( argv[2] ) : 0;
    LONG  cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), cy = WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN );
    ULONG fl = FCF_TITLEBAR | FCF_SIZEBORDER | FCF_MINMAX;
    HWND  client, frame;
    SWP   swp;
    char  line[96];
    ULONG written;

    snprintf( line, sizeof( line ), "login_session_test: screen %ldx%ld\r\n", cx, cy );
    DosWrite( 1, line, strlen( line ), &written );
    check( "the screen is the display's size", cx == w && cy == h );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, WC_STATIC, "Session", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_MAXIMIZE | SWP_SHOW );
    WinQueryWindowPos( frame, &swp );
    check( "a maximized frame covers it", swp.cx >= cx && swp.cy >= cy );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    snprintf( line, sizeof( line ), "login_session_test: done %d/%d\r\n", passed, total );
    DosWrite( 1, line, strlen( line ), &written );
    return( passed == total ? 0 : 1 );
}
