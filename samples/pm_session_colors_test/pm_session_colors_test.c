/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_session_colors_test.c - the system colours are one set for the
 * session (ADR-0154): what one program sets with WinSetSysColors, the
 * others and the desktop follow.
 *
 * The program (the "watcher") opens a window in the middle of the desktop
 * and starts itself again with the argument "setter" (DosExecPgm,
 * EXEC_ASYNC). The setter, another process of the session, sets
 * SYSCLR_BACKGROUND and SYSCLR_WINDOW with WinSetSysColors and ends. The
 * watcher, which never calls WinSetSysColors, must then get
 * WM_SYSCOLORCHANGE and read both new colours with WinQuerySysColor; the
 * integration test sees the desktop drawn in the new SYSCLR_BACKGROUND.
 * Each check is written to stdout:
 *
 *   pm_session_colors_test: <name>: ok
 *   pm_session_colors_test: <name>: FAIL
 *
 * followed by "pm_session_colors_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>

#define NEW_BACKGROUND 0x00405060L  /* a slate blue */
#define NEW_WINDOW     0x00F0E0C0L  /* a pale sand */
#define ID_TIMER       1
#define TIMER_MS       250
/* Ticks before the setter starts, and before the watcher gives up. */
#define START_TICK     4
#define LAST_TICK      40

static int  n_checks = 0, n_passed = 0;
static int  ticks = 0, finished = 0;

static void write_str( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

/* One line in one write: the setter process writes to the same output,
 * and a line written in pieces let its text in between (seen on CI). */
static void check( const char *name, int ok )
{
    char line[160] = "pm_session_colors_test: ";
    strncat( line, name, sizeof( line ) - strlen( line ) - 10 );
    strcat( line, ok ? ": ok\r\n" : ": FAIL\r\n" );
    write_str( line );
    n_checks++;
    if( ok ) n_passed++;
}

static void finish( void )
{
    char line[64];
    char *p = line;
    if( finished ) return;
    finished = 1;
    strcpy( p, "pm_session_colors_test: done " );
    p += strlen( p );
    *p++ = (char)( '0' + n_passed );
    *p++ = '/';
    *p++ = (char)( '0' + n_checks );
    strcpy( p, "\r\n" );
    write_str( line );
}

/* Whether the arguments after the program name say "setter". */
static int is_setter( void )
{
    PTIB tib;
    PPIB pib;
    char *args;
    DosGetInfoBlocks( &tib, &pib );
    args = pib->pib_pchcmd + strlen( pib->pib_pchcmd ) + 1;
    return strstr( args, "setter" ) != NULL;
}

/* Start this program again as the setter, without waiting for it. */
static int start_setter( void )
{
    PTIB        tib;
    PPIB        pib;
    char        self[CCHMAXPATH];
    char        fail[32];
    RESULTCODES res;
    static char args[] = "pm_session_colors_test\0setter\0";
    DosGetInfoBlocks( &tib, &pib );
    if( DosQueryModuleName( pib->pib_hmte, sizeof( self ), self ) != NO_ERROR ) return 0;
    return DosExecPgm( fail, sizeof( fail ), EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)self ) == NO_ERROR;
}

static int setter( void )
{
    HAB  hab = WinInitialize( 0 );
    HMQ  hmq = WinCreateMsgQueue( hab, 0 );
    LONG colors[4] = { SYSCLR_BACKGROUND, NEW_BACKGROUND, SYSCLR_WINDOW, NEW_WINDOW };
    BOOL ok = WinSetSysColors( HWND_DESKTOP, 0, LCOLF_INDRGB, 0, 4, colors );
    write_str( ok ? "pm_session_colors_test (setter): set\r\n" : "pm_session_colors_test (setter): FAIL set\r\n" );
    /* Time for the change to reach the desktop server before the end. */
    DosSleep( 500 );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return ok ? 0 : 1;
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        ticks++;
        if( ticks == START_TICK ) check( "the setter starts", start_setter() );
        if( ticks == LAST_TICK && !finished ) {
            check( "WM_SYSCOLORCHANGE from the other program", 0 );
            finish();
        }
        return 0;
    case WM_SYSCOLORCHANGE:
        if( !finished && ticks >= START_TICK ) {
            check( "WM_SYSCOLORCHANGE from the other program", 1 );
            check( "SYSCLR_BACKGROUND is the setter's",
                   WinQuerySysColor( HWND_DESKTOP, SYSCLR_BACKGROUND, 0 ) == NEW_BACKGROUND );
            check( "SYSCLR_WINDOW is the setter's",
                   WinQuerySysColor( HWND_DESKTOP, SYSCLR_WINDOW, 0 ) == NEW_WINDOW );
            finish();
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, SYSCLR_WINDOW );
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

    if( is_setter() ) return setter();
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    check( "SYSCLR_BACKGROUND starts at its default",
           WinQuerySysColor( HWND_DESKTOP, SYSCLR_BACKGROUND, 0 ) != NEW_BACKGROUND );
    WinRegisterClass( hab, "Watcher", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "Watcher", "Session Colours", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 300, 250, 300, 150, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_TIMER, TIMER_MS );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
