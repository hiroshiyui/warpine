/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_helpart_test.c - pictures in a help panel (ADR-0146 addendum)
 *
 * A help instance with this program's own library (ARTTEST.HLP, a
 * resource written to C:) shows a panel with a fitted picture
 * (:artwork fit.) and a hypergraphic one whose :artlink. links lead to
 * the panel "Two". A GUI script presses Tab and Enter: the picture's
 * first link is selected and followed. A timer reads the help window's
 * title (the parent of the focus window) once a second. Prints
 * "pm_helpart_test: <name>: ok" or "FAIL", then
 * "pm_helpart_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_helpart_test.h"

/* The help window's own title, which stands before the panel's. */
#define WINDOW_TITLE "Help Art Test"

static int passed, total, ticks;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_helpart_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

static void check_title( const char *what, const char *want )
{
    char title[64];
    size_t own = strlen( WINDOW_TITLE " - " );
    HWND text = WinQueryFocus( HWND_DESKTOP );
    title[0] = '\0';
    if( text != NULLHANDLE )
        WinQueryWindowText( WinQueryWindow( text, QW_PARENT ), sizeof( title ), title );
    check( what, strncmp( title, WINDOW_TITLE " - ", own ) == 0 && strcmp( title + own, want ) == 0 );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        ticks++;
        if( ticks == 1 ) check_title( "the pictures' panel shows", "Pictures" );
        if( ticks == 4 ) {
            check_title( "Tab, Enter: the picture's link, Two", "Two" );
            printf( "pm_helpart_test: done %d/%d\n", passed, total );
            fflush( stdout );
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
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

int main( void )
{
    HAB      hab = WinInitialize( 0 );
    HMQ      hmq = WinCreateMsgQueue( hab, 0 );
    QMSG     qmsg;
    HWND     frame, client, help;
    HELPINIT hinit;
    ULONG    flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    PVOID    res;
    ULONG    size = 0, written, action;
    HFILE    hf;
    BOOL     wrote = FALSE;

    WinRegisterClass( hab, "HelpArtTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "HelpArtTest", "PM Help Art Test", 0, NULLHANDLE,
                                ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 20, 20, 200, 100, SWP_MOVE | SWP_SIZE | SWP_SHOW );

    if( DosGetResource( NULLHANDLE, RT_ARTTEST, ID_ARTTEST, &res ) == NO_ERROR ) {
        DosQueryResourceSize( NULLHANDLE, RT_ARTTEST, ID_ARTTEST, &size );
        if( DosOpen( "C:\\ARTTEST.HLP", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                     OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) {
            wrote = DosWrite( hf, res, size, &written ) == NO_ERROR && written == size && size > 0;
            DosClose( hf );
        }
        DosFreeResource( res );
    }
    check( "the library written from its resource", wrote );
    memset( &hinit, 0, sizeof( hinit ) );
    hinit.cb = sizeof( HELPINIT );
    hinit.pszHelpWindowTitle = WINDOW_TITLE;
    hinit.pszHelpLibraryName = "C:\\ARTTEST.HLP";
    help = WinCreateHelpInstance( hab, &hinit );
    check( "WinCreateHelpInstance", help != NULLHANDLE );
    check( "WinAssociateHelpInstance", WinAssociateHelpInstance( help, frame ) );
    check( "HM_DISPLAY_HELP",
           (LONG)WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( 1 ), MPFROMSHORT( HM_RESOURCEID ) ) == 0 );
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyHelpInstance( help );
    DosDelete( "C:\\ARTTEST.HLP" );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}
