/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_journal_test.c - what a journal holds besides the input (ADR-0249):
 *
 *   - WM_JOURNALNOTIFY: a journal-record hook hears what
 *     WinGetPhysKeyState and WinQueryQueueStatus tell anew, once; played
 *     by a journal-playback hook, they give the same answers again until
 *     the playback ends;
 *   - WM_MOUSEMAP: played, it makes button 1 of the mouse button 2, and
 *     button 1 again.
 *
 * Each check is written to stdout as "pm_journal_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by "pm_journal_test: done
 * <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define SC_A     0x1E
#define PRESSED  0x8001         /* down, and pressed since the last call */
#define DOWN     0x8000
#define WAITING  ( (ULONG)QS_TIMER << 16 )
#define MAX_TOLD 8

static HAB   hab;
static HWND  frame, client;
static int   n_checks, n_passed;
static struct { ULONG command, what; } told[MAX_TOLD];
static int   n_told;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_journal_test: %s: ok\n", name );
    } else {
        printf( "pm_journal_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static VOID EXPENTRY RecordHook( HAB h, PQMSG pqmsg )
{
    (void)h;
    if( pqmsg->msg == WM_JOURNALNOTIFY && n_told < MAX_TOLD ) {
        told[n_told].command = LONGFROMMP( pqmsg->mp1 );
        told[n_told].what = LONGFROMMP( pqmsg->mp2 );
        n_told++;
    }
}

/* What is played, one after the other, at once. */
static struct { ULONG msg, mp1, mp2; } script[] = {
    { WM_JOURNALNOTIFY, JRN_PHYSKEYSTATE, SC_A | (ULONG)PRESSED << 16 },
    { WM_JOURNALNOTIFY, JRN_QUEUESTATUS, WAITING | QS_TIMER },
    { WM_BUTTON1DOWN, 0, 0 },
    { WM_BUTTON1UP, 0, 0 },
    { WM_MOUSEMAP, 1, 2 },
    { WM_BUTTON1DOWN, 0, 0 },
    { WM_BUTTON1UP, 0, 0 },
    { WM_MOUSEMAP, 1, 1 },
    { WM_BUTTON1DOWN, 0, 0 },
    { WM_BUTTON1UP, 0, 0 }
};
#define N_SCRIPT ( (int)( sizeof( script ) / sizeof( script[0] ) ) )
static int played;

static ULONG EXPENTRY PlaybackHook( HAB h, BOOL skip, PQMSG pqmsg )
{
    POINTL ptl;
    (void)h;
    if( skip ) { played++; return 0; }
    memset( pqmsg, 0, sizeof( QMSG ) );
    if( played >= N_SCRIPT ) return 10;
    ptl.x = ptl.y = 50;
    WinMapWindowPoints( client, HWND_DESKTOP, &ptl, 1 );
    pqmsg->ptl = ptl;
    pqmsg->msg = script[played].msg;
    pqmsg->mp1 = MPFROMLONG( script[played].mp1 );
    pqmsg->mp2 = MPFROMLONG( script[played].mp2 );
    return 0;
}

/* The next button that goes down. */
static ULONG button( void )
{
    QMSG qmsg;

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) {
        WinDispatchMsg( hab, &qmsg );
        switch( qmsg.msg ) {
        case WM_BUTTON1DOWN: case WM_BUTTON2DOWN: case WM_BUTTON3DOWN: return qmsg.msg;
        }
    }
    return 0;
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static void recording( void )
{
    ULONG status;

    WinGetPhysKeyState( HWND_DESKTOP, SC_A );
    equal( "a record hook is set", WinSetHook( hab, HMQ_CURRENT, HK_JOURNALRECORD, (PFN)RecordHook, NULLHANDLE ), TRUE );
    equal( "the key is up", WinGetPhysKeyState( HWND_DESKTOP, SC_A ), 0 );
    equal( "which the hook hears", n_told, 1 );
    equal( "as a key's state", told[0].command, JRN_PHYSKEYSTATE );
    equal( "of that key", told[0].what, SC_A );
    WinGetPhysKeyState( HWND_DESKTOP, SC_A );
    equal( "nothing new is not told", n_told, 1 );
    status = WinQueryQueueStatus( HWND_DESKTOP );
    equal( "the queue's status is", n_told, 2 );
    equal( "as what it is", told[1].command, JRN_QUEUESTATUS );
    equal( "with its bits", told[1].what, (LONG)status );
    WinPostMsg( client, WM_TIMER, 0, 0 );
    status = WinQueryQueueStatus( HWND_DESKTOP );
    equal( "a message came", status & QS_TIMER, QS_TIMER );
    equal( "the hook hears it", n_told == 3 && told[2].what == status, TRUE );
    WinReleaseHook( hab, HMQ_CURRENT, HK_JOURNALRECORD, (PFN)RecordHook, NULLHANDLE );
}

static void playing( void )
{
    equal( "a playback hook is set", WinSetHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PlaybackHook, NULLHANDLE ), TRUE );
    equal( "button 1 is played", button(), WM_BUTTON1DOWN );
    equal( "the key's state was before it", WinGetPhysKeyState( HWND_DESKTOP, SC_A ) & 0xFFFF, PRESSED );
    equal( "pressed since the last call it is once", WinGetPhysKeyState( HWND_DESKTOP, SC_A ) & 0xFFFF, DOWN );
    equal( "so was the queue's status", WinQueryQueueStatus( HWND_DESKTOP ), WAITING | QS_TIMER );
    equal( "new it is once", WinQueryQueueStatus( HWND_DESKTOP ), WAITING );
    equal( "button 1 counts as 2", button(), WM_BUTTON2DOWN );
    equal( "and as 1 again", button(), WM_BUTTON1DOWN );
    WinReleaseHook( hab, NULLHANDLE, HK_JOURNALPLAYBACK, (PFN)PlaybackHook, NULLHANDLE );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;
    QMSG  qmsg;
    HMQ   hmq;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)"Journal", WndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PSZ)"Journal", (PSZ)"A journal", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 200, 300, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );

    recording();
    playing();
    /* With no message to read, the playback's end is seen by the loop. */
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
    equal( "after the playback the key is up", WinGetPhysKeyState( HWND_DESKTOP, SC_A ), 0 );

    printf( "pm_journal_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
