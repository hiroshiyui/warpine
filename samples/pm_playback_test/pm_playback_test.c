/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_playback_test.c - message interest and journal playback (round seven P3)
 *
 * Checks, through the API:
 *
 *   - WinSetMsgInterest without a message-control hook changes nothing
 *     (FALSE);
 *   - with one (HK_MSGCONTROL), WinSetMsgInterest and WinSetClassMsgInterest
 *     call it (MCHK_MSGINTEREST with the window, MCHK_CLASSMSGINTEREST with
 *     the class name) and succeed;
 *   - the message loop then never sees a message of no interest
 *     (SMI_NOINTEREST), the window procedure gets one to be auto-dispatched
 *     (SMI_AUTODISPATCH) without the loop seeing it, and other messages
 *     come as before;
 *   - a journal-playback hook (HK_JOURNALPLAYBACK, on the system queue)
 *     plays "abc" as WM_CHAR to the focus window, the second key after a
 *     30 ms wait it asks for, each key once (fSkip moving past a and b);
 *     then the program releases it;
 *   - WinPeekMsg plays too (round eight P2): a key due now is played and
 *     peeked at once, and one due later makes WinPeekMsg return FALSE
 *     without waiting.
 *
 * Each check is written to stdout:
 *
 *   pm_playback_test: <name>: ok
 *   pm_playback_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_playback_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#ifndef SMI_NOINTEREST
#define SMI_NOINTEREST    0x0001
#define SMI_INTEREST      0x0002
#define SMI_AUTODISPATCH  0x0008
#endif
#ifndef MCHK_MSGINTEREST
#define MCHK_MSGINTEREST       1
#define MCHK_CLASSMSGINTEREST  2
#endif

#define WM_DROPPED     (WM_USER + 1)
#define WM_AUTO        (WM_USER + 2)
#define WM_NORMAL      (WM_USER + 3)
#define WM_START_PLAY  (WM_USER + 4)
#define WM_STOP_PLAY   (WM_USER + 5)

static HAB   hab;
static HWND  frame, client;
static int   n_checks = 0, n_passed = 0;
static long  hook_contexts[4];
static int   hook_calls = 0;
static char  hook_class[32];
static int   proc_auto = 0, loop_dropped = 0, loop_auto = 0;
static char  typed[16];
static int   n_typed = 0;
static const char script[] = "abc";
static int   played = 0;          /* the current message of the script */
static ULONG asked_at = 0;        /* when the hook first asked to wait */
static ULONG peek_delay = 0;      /* what PeekHook asks to wait */
static int   peek_skips = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, long got, long want )
{
    char line[200];
    if( got == want ) {
        sprintf( line, "pm_playback_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_playback_test: %s: FAIL got %ld want %ld\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static BOOL EXPENTRY MsgControlHook( HAB h, LONG idContext, HWND hwnd, PSZ pszClassname,
                                     ULONG usMsgclass, LONG idControl, PBOOL fSuccess )
{
    if( hook_calls < 4 ) hook_contexts[hook_calls] = idContext;
    hook_calls++;
    if( idContext == MCHK_CLASSMSGINTEREST && pszClassname ) {
        strncpy( hook_class, pszClassname, sizeof( hook_class ) - 1 );
    }
    *fSuccess = TRUE;
    return FALSE;
}

/* Plays the script: "a" at once, "b" after 30 ms, "c" at once. */
static ULONG EXPENTRY PlaybackHook( HAB h, BOOL fSkip, PQMSG pqmsg )
{
    ULONG now;
    if( fSkip ) {
        played++;
        asked_at = 0;
        return 0;
    }
    now = pqmsg->time;   /* the current time, set before the call */
    if( played >= (int)strlen( script ) ) {
        /* Done: a message that plays nothing, until it is released. */
        memset( pqmsg, 0, sizeof( QMSG ) );
        pqmsg->msg = WM_NULL;
        return 0;
    }
    memset( pqmsg, 0, sizeof( QMSG ) );
    pqmsg->msg = WM_CHAR;
    pqmsg->mp1 = MPFROMSH2CH( KC_CHAR, 1, 0 );
    pqmsg->mp2 = MPFROM2SHORT( script[played], 0 );
    if( played == 1 ) {
        if( asked_at == 0 ) asked_at = now;
        if( now - asked_at < 30 ) return 30 - ( now - asked_at );
    }
    return 0;
}

/* Plays 'x' again and again, due after peek_delay ms. */
static ULONG EXPENTRY PeekHook( HAB h, BOOL fSkip, PQMSG pqmsg )
{
    (void)h;
    if( fSkip ) { peek_skips++; return 0; }
    memset( pqmsg, 0, sizeof( QMSG ) );
    pqmsg->msg = WM_CHAR;
    pqmsg->mp1 = MPFROMSH2CH( KC_CHAR, 1, 0 );
    pqmsg->mp2 = MPFROM2SHORT( 'x', 0 );
    return peek_delay;
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_AUTO:
        proc_auto++;
        return 0;
    case WM_NORMAL:
        check( "the loop never saw the message of no interest", loop_dropped, 0 );
        check( "  nor the auto-dispatched one", loop_auto, 0 );
        check( "  which the window procedure got", proc_auto, 1 );
        WinPostMsg( hwnd, WM_START_PLAY, 0, 0 );
        return 0;
    case WM_START_PLAY:
        WinSetFocus( HWND_DESKTOP, hwnd );
        check( "WinSetHook(HK_JOURNALPLAYBACK) on the system queue",
               WinSetHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PlaybackHook, NULLHANDLE ), 1 );
        return 0;
    case WM_CHAR:
        if( SHORT1FROMMP( mp1 ) & KC_CHAR && n_typed < (int)sizeof( typed ) - 1 ) {
            typed[n_typed++] = (char)SHORT1FROMMP( mp2 );
            if( n_typed == 3 ) WinPostMsg( hwnd, WM_STOP_PLAY, 0, 0 );
        }
        return (MRESULT)TRUE;
    case WM_STOP_PLAY: {
        char line[64];
        check( "WinReleaseHook ends the playback",
               WinReleaseHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PlaybackHook, NULLHANDLE ), 1 );
        check( "the hook played abc to the focus window", strcmp( typed, "abc" ), 0 );
        /* Skipped past a and b, each once (c is the current message
         * when the hook is released). */
        check( "  each key once, waiting as it asked", played, 2 );
        (void)line;
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "PbTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "PbTest", "Playback", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 200, 300, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );

    check( "WinSetMsgInterest without a message-control hook does nothing",
           WinSetMsgInterest( client, WM_DROPPED, SMI_NOINTEREST ), 0 );
    WinSetHook( hab, HMQ_CURRENT, HK_MSGCONTROL, (PFN)MsgControlHook, NULLHANDLE );
    check( "WinSetMsgInterest(SMI_NOINTEREST) with the hook", WinSetMsgInterest( client, WM_DROPPED, SMI_NOINTEREST ), 1 );
    check( "  the hook was told MCHK_MSGINTEREST", hook_contexts[0], MCHK_MSGINTEREST );
    check( "WinSetClassMsgInterest(SMI_AUTODISPATCH)",
           WinSetClassMsgInterest( hab, "PbTest", WM_AUTO, SMI_AUTODISPATCH ), 1 );
    check( "  the hook was told MCHK_CLASSMSGINTEREST", hook_contexts[1], MCHK_CLASSMSGINTEREST );
    check( "  with the class name", strcmp( hook_class, "PbTest" ), 0 );

    WinPostMsg( client, WM_DROPPED, 0, 0 );
    WinPostMsg( client, WM_AUTO, 0, 0 );
    WinPostMsg( client, WM_NORMAL, 0, 0 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) {
        if( qmsg.msg == WM_DROPPED ) loop_dropped++;
        if( qmsg.msg == WM_AUTO ) loop_auto++;
        WinDispatchMsg( hab, &qmsg );
    }

    /* WinPeekMsg plays a journal too. */
    {
        char  line[64];
        ULONG start;
        check( "WinSetHook(HK_JOURNALPLAYBACK) for WinPeekMsg",
               WinSetHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PeekHook, NULLHANDLE ), 1 );
        check( "WinPeekMsg plays a key due now",
               WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_CHAR, WM_CHAR, PM_REMOVE ), 1 );
        check( "  the played key", SHORT1FROMMP( qmsg.mp2 ), 'x' );
        peek_delay = 5000;
        start = WinGetCurrentTime( hab );
        check( "WinPeekMsg with a key due later", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_CHAR, WM_CHAR, PM_REMOVE ), 0 );
        check( "  returns at once", WinGetCurrentTime( hab ) - start < 1000, 1 );
        check( "  moved past the key it played", peek_skips, 1 );
        WinReleaseHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PeekHook, NULLHANDLE );
        sprintf( line, "pm_playback_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
