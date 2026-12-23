/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_recover_test.c - programs whose desktop server died are on the next
 * one with what they had (ADR-0224).
 *
 * The program opens a window and starts itself again as a "peer", another
 * program with a window. It adds a system atom, sets a system colour and
 * the clipboard's text, notes the handles it holds, and writes
 *
 *   pm_recover_test: kill the desktop server
 *
 * Whoever runs the test does so, then makes the file C:\KILLED. The
 * program goes on in its message loop until the peer answers a message
 * again (a send fails while there is no server), checks that every handle
 * names what it named, that a program started now ("late") gets the
 * session's colour and clipboard, and that keys arrive (the test's script
 * types them all the time). With the argument "empty" it empties the
 * clipboard after setting it, and nothing of it may be back. Each check is written to stdout as
 * "pm_recover_test: <name>: ok" or ": FAIL", then "done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ID_TIMER    1
#define TIMER_MS    100
#define WM_ASK      (WM_USER + 1)   /* the peer answers mp1 + 1 */
#define WM_PEER     (WM_USER + 2)   /* the peer's client window */
#define NEW_WINDOW  0x00F0E0C0L
#define KEPT_TEXT   "Kept text"
#define KEPT_ATOM   "PM_RECOVER_KEPT"
#define KILLED_FILE "C:\\KILLED"
/* Ticks a stage may take, and the peer lives at most. */
#define STAGE_TICKS 300
#define PEER_TICKS  900

static int     n_checks, n_passed, ticks, keys;
static int     emptied;    /* the argument "empty" */
static enum { START, WAIT_PEER, WAIT_KILL, WAIT_BACK, WAIT_KEY, DONE } stage = START;
static HAB     hab;
static HWND    frame, client, peer, peer_frame;
static ATOM    kept;
static HSWITCH peer_switch;

/* One line in one write: the other programs write to the same output. */
static void say( const char *text )
{
    char  line[200];
    ULONG n;
    sprintf( line, "pm_recover_test: %.170s\r\n", text );
    DosWrite( 1, line, strlen( line ), &n );
}

static void check( const char *name, int ok )
{
    char line[180];
    sprintf( line, "%s: %s", name, ok ? "ok" : "FAIL" );
    say( line );
    n_checks++;
    if( ok ) n_passed++;
}

static void finish( void )
{
    char line[40];
    if( stage == DONE ) return;
    stage = DONE;
    sprintf( line, "done %d/%d", n_passed, n_checks );
    say( line );
    if( peer ) WinPostMsg( peer, WM_CLOSE, 0, 0 );
    WinPostMsg( client, WM_QUIT, 0, 0 );
}

static const char *arguments( void )
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks( &tib, &pib );
    return pib->pib_pchcmd + strlen( pib->pib_pchcmd ) + 1;
}

/* This program again with `arg`: whether it started and, waited for
 * (EXEC_SYNC), ended with 0. */
static int again( const char *arg, ULONG flags )
{
    PTIB        tib;
    PPIB        pib;
    char        self[CCHMAXPATH], fail[32], args[80];
    RESULTCODES res;
    memset( args, 0, sizeof( args ) );
    strcpy( args, "pm_recover_test" );
    strcpy( args + strlen( args ) + 1, arg );
    DosGetInfoBlocks( &tib, &pib );
    if( DosQueryModuleName( pib->pib_hmte, sizeof( self ), self ) != NO_ERROR ) return 0;
    if( DosExecPgm( fail, sizeof( fail ), flags, args, NULL, &res, self ) != NO_ERROR ) return 0;
    return flags != EXEC_SYNC || ( res.codeTerminate == TC_EXIT && res.codeResult == 0 );
}

static int clipboard_is_kept( void )
{
    PSZ text;
    int ok = 0;
    if( !WinOpenClipbrd( hab ) ) return 0;
    text = (PSZ)WinQueryClipbrdData( hab, CF_TEXT );
    if( text ) ok = strcmp( text, KEPT_TEXT ) == 0;
    WinCloseClipbrd( hab );
    return emptied ? text == NULL : ok;
}

static int set_clipboard( void )
{
    PVOID p;
    int   ok = 0;
    if( DosAllocSharedMem( &p, NULL, 4096, OBJ_GIVEABLE | PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 0;
    strcpy( (char *)p, KEPT_TEXT );
    if( WinOpenClipbrd( hab ) ) {
        WinEmptyClipbrd( hab );
        ok = WinSetClipbrdData( hab, (ULONG)p, CF_TEXT, CFI_POINTER );
        if( emptied ) WinEmptyClipbrd( hab );
        WinCloseClipbrd( hab );
    }
    return ok;
}

/* The peer is known: what the session is to keep. */
static void set_up( void )
{
    LONG    colors[2] = { SYSCLR_WINDOW, NEW_WINDOW };
    HATOMTBL table = WinQuerySystemAtomTable();
    peer_frame = WinQueryWindow( peer, QW_PARENT );
    peer_switch = WinQuerySwitchHandle( peer_frame, 0 );
    kept = WinAddAtom( table, KEPT_ATOM );
    check( "the peer's frame and switch entry, an atom added twice",
           peer_frame && peer_switch && kept && WinAddAtom( table, KEPT_ATOM ) == kept );
    check( "a system colour and the clipboard set",
           WinSetSysColors( HWND_DESKTOP, 0, LCOLF_INDRGB, 0, 2, colors ) && set_clipboard() );
    WinSetActiveWindow( HWND_DESKTOP, frame );
    /* The colour is told to the server, not asked of it: give it time.
     * An atom is there once its call returned, however soon the end. */
    DosSleep( 300 );
    WinAddAtom( table, KEPT_ATOM );
    say( "kill the desktop server" );
}

/* A server again: everything as it was. */
static void check_kept( void )
{
    HATOMTBL table = WinQuerySystemAtomTable();
    ULONG    usage = 0;
    SWCNTRL  entry;
    char     text[64] = "";
    check( "the peer answers at its handle", 1 );
    check( "... whose frame has its title", WinQueryWindowText( peer_frame, sizeof( text ), text ) && strcmp( text, "Peer" ) == 0 );
    usage = WinQueryAtomUsage( table, kept );
    check( "the atom names its name, used three times", WinFindAtom( table, KEPT_ATOM ) == kept && usage == 3 );
    memset( &entry, 0, sizeof( entry ) );
    check( "the peer's switch entry by its handle",
           WinQuerySwitchHandle( peer_frame, 0 ) == peer_switch && WinQuerySwitchEntry( peer_switch, &entry ) == 0
           && entry.hwnd == peer_frame );
    check( "the active window is still active", WinQueryActiveWindow( HWND_DESKTOP ) == frame );
    check( "the clipboard's text", clipboard_is_kept() );
    check( "a program started now has the session's colour and clipboard", again( emptied ? "late empty" : "late", EXEC_SYNC ) );
    check( "... and took no window's handle: the peer answers again",
           (ULONG)WinSendMsg( peer, WM_ASK, MPFROMLONG( 6 ), 0 ) == 7 );
}

static void tick( void )
{
    FILESTATUS3 st;
    ticks++;
    if( ticks > STAGE_TICKS ) {
        check( stage == WAIT_PEER ? "the peer starts" : stage == WAIT_KILL ? "the desktop server is killed"
               : stage == WAIT_KEY ? "keys arrive" : "the peer answers at its handle", 0 );
        finish();
        return;
    }
    switch( stage ) {
    case START: {
        char arg[32];
        sprintf( arg, "peer %lu", (ULONG)client );
        stage = WAIT_PEER;
        if( !again( arg, EXEC_ASYNC ) ) { check( "the peer starts", 0 ); finish(); }
        break;
    }
    case WAIT_KILL:
        if( DosQueryPathInfo( KILLED_FILE, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR ) { stage = WAIT_BACK; ticks = 0; }
        break;
    case WAIT_BACK:
        if( (ULONG)WinSendMsg( peer, WM_ASK, MPFROMLONG( 41 ), 0 ) != 42 ) break;
        check_kept();
        keys = 0;
        ticks = 0;
        stage = WAIT_KEY;
        break;
    case WAIT_KEY:
        if( keys >= 2 ) { check( "keys arrive", 1 ); finish(); }
        break;
    default:
        break;
    }
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    RECTL r;
    HPS   hps;
    switch( msg ) {
    case WM_TIMER:
        tick();
        return 0;
    case WM_CHAR:
        if( !( SHORT1FROMMP( mp1 ) & KC_KEYUP ) ) keys++;
        return MRFROMLONG( TRUE );
    case WM_PEER:
        peer = (HWND)LONGFROMMP( mp1 );
        stage = WAIT_KILL;
        ticks = 0;
        set_up();
        return 0;
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY PeerWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_ASK:
        return MRFROMLONG( LONGFROMMP( mp1 ) + 1 );
    case WM_TIMER:
        if( ++ticks > PEER_TICKS ) WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    case WM_ERASEBACKGROUND:
        return MRFROMLONG( TRUE );
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static HWND window( PFNWP proc, PSZ title, SHORT x, HWND *inside )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER | FCF_TASKLIST;
    HWND  f;
    WinRegisterClass( hab, title, proc, CS_SIZEREDRAW, 0 );
    f = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, title, title, 0, NULLHANDLE, 1, inside );
    WinSetWindowPos( f, HWND_TOP, x, 250, 300, 150, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, *inside, ID_TIMER, TIMER_MS );
    return f;
}

int main( void )
{
    const char *args = arguments();
    const char *mode = strstr( args, "peer " );
    HMQ         hmq;
    QMSG        qmsg;
    int         rc = 0;
    emptied = strstr( args, "empty" ) != NULL;
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    if( strstr( args, "late" ) ) {
        rc = WinQuerySysColor( HWND_DESKTOP, SYSCLR_WINDOW, 0 ) == NEW_WINDOW && clipboard_is_kept() ? 0 : 1;
    } else {
        if( mode ) {
            frame = window( PeerWndProc, "Peer", 420, &client );
            WinPostMsg( (HWND)strtoul( mode + 5, NULL, 10 ), WM_PEER, MPFROMLONG( client ), 0 );
        } else {
            frame = window( ClientWndProc, "Recover", 100, &client );
        }
        while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
        WinDestroyWindow( frame );
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return rc;
}
