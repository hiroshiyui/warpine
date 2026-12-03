/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_crash_test.c - a PM program that traps on purpose, for Warpine's
 * crash box (ADR-0151).
 *
 * It opens a window, writes "pm_crash_test: about to trap" to stdout and,
 * a second later, writes through a NULL pointer without an exception
 * handler. Warpine then shows its crash box over the desktop and ends the
 * process once the box is closed (or at once with WARPINE_CRASH_DIALOG=off).
 *
 * "pm_crash_test handler" first registers an exception handler that
 * prints "pm_crash_test: handler passed it on" and answers
 * XCPT_CONTINUE_SEARCH: the trap reaches the end of the chain, and the box
 * shows all the same (ADR-0151 addendum).
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#include <os2.h>
#include <string.h>

#define ID_MAIN  1
#define ID_TIMER 1

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

/* Passes every exception on, once said. */
static ULONG _System PassOn( PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                             PCONTEXTRECORD ctx, PVOID dispatch )
{
    (void)reg; (void)ctx; (void)dispatch;
    if( rep->ExceptionNum == XCPT_ACCESS_VIOLATION )
        write_stdout( "pm_crash_test: handler passed it on\r\n" );
    return XCPT_CONTINUE_SEARCH;
}

/* Whether the command line's arguments say "handler". */
static int wants_handler( void )
{
    PTIB  tib;
    PPIB  pib;
    char *args;
    DosGetInfoBlocks( &tib, &pib );
    args = pib->pib_pchcmd + strlen( pib->pib_pchcmd ) + 1;
    return strstr( args, "handler" ) != NULL;
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER: {
        volatile int *nowhere = NULL;
        WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
        write_stdout( "pm_crash_test: about to trap\r\n" );
        *nowhere = 42;
        write_stdout( "pm_crash_test: FAIL still running\r\n" );
        return 0;
    }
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
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    EXCEPTIONREGISTRATIONRECORD reg = { NULL, NULL };

    if( wants_handler() ) {
        reg.ExceptionHandler = (ERR)PassOn;
        DosSetExceptionHandler( &reg );
    }

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "Crash", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "Crash", "PM Crash Test", 0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 500, 300, 150, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    if( reg.ExceptionHandler != NULL )
        DosUnsetExceptionHandler( &reg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
