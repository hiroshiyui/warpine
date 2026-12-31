/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_helpview_test.c - the help window's viewer (ADR-0146 phase 2)
 *
 * A help instance with Warpine's WPHELP.HLP shows the Objects panel,
 * whose "See also" links name the Folders and Data files panels. A GUI
 * script works the viewer from the keyboard, and a timer reads the help
 * window's title (the parent of the focus window) once a second:
 *
 *   tick 1: Objects    (HM_DISPLAY_HELP)
 *   Tab, Enter         -> the first link: Folders
 *   tick 2: Folders
 *   Esc                -> back: Objects
 *   tick 3: Objects
 *   Tab, Tab, Enter    -> the second link: Data files
 *   tick 4: Data files
 *   click on its link  -> Objects
 *   tick 5: Objects; then a second instance shows its own library's
 *           panel (HVTEST.HLP, a resource of this program written to
 *           C:), whose link starts a program (reftype=launch): this
 *           program, which in its "launched" mode writes C:\HVLAUNCH.TXT
 *   Tab, Enter         -> the launch link followed
 *   Tab, Enter         -> the next link: WPHELP.HLP's Folders panel (a
 *                         link into another library, database=)
 *   ticks 9-12: C:\HVLAUNCH.TXT appears, the title is Folders
 *
 * then the program ends. Each check is written to stdout:
 *
 *   pm_helpview_test: <name>: ok
 *   pm_helpview_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_helpview_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include "pm_helpview_test.h"

/* The help window's own title, which stands before the panel's. */
#define WINDOW_TITLE "Help Viewer Test"

static int   n_checks = 0, n_passed = 0;
static int   ticks = 0;
static HWND  frame = NULLHANDLE, help2 = NULLHANDLE;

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
    char *p = append_str( line, "pm_helpview_test: " );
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

/* The help window's title: the parent of the focus window (its viewer). */
static void check_title( const char *what, const char *want )
{
    char title[64];
    size_t own = strlen( WINDOW_TITLE " - " );
    HWND text = WinQueryFocus( HWND_DESKTOP );
    title[0] = '\0';
    if( text != NULLHANDLE )
        WinQueryWindowText( WinQueryWindow( text, QW_PARENT ), sizeof( title ), title );
    check( what, strncmp( title, WINDOW_TITLE " - ", own ) == 0 && strcmp( title + own, want ) == 0, TRUE );
}

/* Whether the launched copy has written C:\HVLAUNCH.TXT. */
static BOOL launched( void )
{
    FILESTATUS3 fs;
    return( DosQueryPathInfo( "C:\\HVLAUNCH.TXT", FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        ticks++;
        if( ticks == 1 ) check_title( "the Objects panel shows", "Objects" );
        if( ticks == 2 ) check_title( "Tab, Enter: its first link, Folders", "Folders" );
        if( ticks == 3 ) check_title( "Esc: back to Objects", "Objects" );
        if( ticks == 4 ) check_title( "Tab, Tab, Enter: the second link, Data files", "Data files" );
        if( ticks == 5 ) {
            check_title( "a click on Data files' link: Objects", "Objects" );
            check( "a second library's panel",
                   (LONG)WinSendMsg( help2, HM_DISPLAY_HELP, MPFROMSHORT( 1 ), MPFROMSHORT( HM_RESOURCEID ) ), 0 );
        }
        if( ticks >= 9 && ( launched() || ticks == 12 ) ) {
            check( "a launch link started its program", launched(), TRUE );
            check_title( "Tab, Enter: a link into another library, Folders", "Folders" );
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;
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

int main( int argc, char **argv )
{
    HAB      hab;
    HMQ      hmq;
    QMSG     qmsg;
    HWND     client, help;
    HELPINIT hinit;
    ULONG    flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    char     line[64], *p;

    /* The copy a launch link starts: leave the file behind. */
    if( argc > 1 && strcmp( argv[1], "launched" ) == 0 ) {
        HFILE hf;
        ULONG action;
        if( DosOpen( "C:\\HVLAUNCH.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                     OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR )
            DosClose( hf );
        return 0;
    }
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "HelpViewTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "HelpViewTest",
                                "PM Help Viewer Test", 0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 20, 20, 200, 100, SWP_MOVE | SWP_SIZE | SWP_SHOW );

    memset( &hinit, 0, sizeof( hinit ) );
    hinit.cb = sizeof( HELPINIT );
    hinit.pszHelpWindowTitle = WINDOW_TITLE;
    hinit.pszHelpLibraryName = "WPHELP.HLP";
    help = WinCreateHelpInstance( hab, &hinit );
    check( "WinCreateHelpInstance", help != NULLHANDLE, TRUE );
    check( "WinAssociateHelpInstance", WinAssociateHelpInstance( help, frame ), TRUE );
    check( "HM_DISPLAY_HELP",
           (LONG)WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( PANEL_OBJECTS ), MPFROMSHORT( HM_RESOURCEID ) ), 0 );
    /* The second library lies beside this program; the launch link names
     * a copy of it on C:. */
    {
        PVOID res;
        ULONG size = 0, written, action;
        HFILE hf;
        BOOL  wrote = FALSE;
        DosDelete( "C:\\HVLAUNCH.TXT" );
        if( DosGetResource( NULLHANDLE, RT_HVTEST, ID_HVTEST, &res ) == NO_ERROR ) {
            DosQueryResourceSize( NULLHANDLE, RT_HVTEST, ID_HVTEST, &size );
            if( DosOpen( "C:\\HVTEST.HLP", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                         OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) {
                wrote = DosWrite( hf, res, size, &written ) == NO_ERROR && written == size && size > 0;
                DosClose( hf );
            }
            DosFreeResource( res );
        }
        check( "the second library written from its resource", wrote, TRUE );
        hinit.pszHelpLibraryName = "C:\\HVTEST.HLP";
        help2 = WinCreateHelpInstance( hab, &hinit );
        check( "a second help instance", help2 != NULLHANDLE, TRUE );
    }
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    p = append_str( line, "pm_helpview_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyHelpInstance( help );
    WinDestroyHelpInstance( help2 );
    DosDelete( "C:\\HVTEST.HLP" );
    DosDelete( "C:\\HVLAUNCH.TXT" );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
