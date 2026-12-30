/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_sysmodal_test.c - who gets the user's input, and what a queue tells of
 * itself (ADR-0249).
 *
 *   - WinSetSysModalWindow: clicks and keys go to one window and what
 *     belongs to it; the others are neither disabled nor told; a window made
 *     active takes the state over; the end of the window ends it.
 *   - WinEnablePhysInput: nothing of the keyboard and the mouse is queued.
 *   - WinSetKeyboardStateTable, WinQueryQueueInfo, WinCancelShutdown,
 *     WinQueryObjectWindow, WinSetErrorInfo.
 *   - WinSetMsgMode and WinSetSynchroMode ask the message-control hook.
 *
 * Each check is written to stdout:
 *
 *   pm_sysmodal_test: <name>: ok
 *   pm_sysmodal_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_sysmodal_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_PM
#define INCL_WINERRORS
#define INCL_WINSEI
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* Not in Open Watcom's headers. */
#ifndef PMERR_CANNOT_SET_FOCUS
#define PMERR_CANNOT_SET_FOCUS 0x1037
#endif
#ifndef MCHK_MSGMODE
#define MCHK_SYNCHRONISATION   3
#define MCHK_MSGMODE           4
#endif

#define TIMER_ID      1
#define NO_INPUT_TIME 2500          /* ms without physical input */
#define KEYS          256
#define MSG_SHOWN     (WM_USER + 1)

static HAB   hab;
static HMQ   hmq;
static HWND  frames[2], clients[2];
static int   n_checks, n_passed;
static int   clicks[2], chars[2], told[2];
static int   group;
static ULONG hook_context, hook_control;
static BOOL  hook_says = TRUE;

static void check( const char *name, ULONG got, ULONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_sysmodal_test: %s: ok\n", name );
    } else {
        printf( "pm_sysmodal_test: %s: FAIL got %lu want %lu\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static ULONG error( void ) { return ERRORIDERROR( WinGetLastError( hab ) ); }

static void clear( void )
{
    memset( clicks, 0, sizeof clicks );
    memset( chars, 0, sizeof chars );
    memset( told, 0, sizeof told );
}

/* F5 after what the script did: the group is over. */
static void group_over( void )
{
    switch( ++group ) {
    case 1:
        check( "the other frame gets no click", clicks[0], 0 );
        check( "the system-modal one does", clicks[1], 1 );
        check( "a key goes to it, though the other is active", chars[0] == 0 && chars[1] > 0, TRUE );
        check( "the state ends", WinSetSysModalWindow( HWND_DESKTOP, NULLHANDLE ), TRUE );
        check( "and is nobody's", WinQuerySysModalWindow( HWND_DESKTOP ) == NULLHANDLE, TRUE );
        break;
    case 2:
        check( "now the other frame gets its click", clicks[0], 1 );
        check( "input was on", WinEnablePhysInput( HWND_DESKTOP, FALSE ), TRUE );
        check( "input is off", WinIsPhysInputEnabled( HWND_DESKTOP ), FALSE );
        WinStartTimer( hab, clients[0], TIMER_ID, NO_INPUT_TIME );
        break;
    case 3:
        check( "a click after it", clicks[0], 1 );
        WinPostMsg( clients[0], WM_QUIT, 0, 0 );
        break;
    }
    clear();
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    int i = hwnd == clients[1];

    switch( msg ) {
    case WM_BUTTON1DOWN:
        clicks[i]++;
        return MRFROMSHORT( TRUE );
    case WM_CHAR:
        if( SHORT1FROMMP( mp1 ) & KC_KEYUP ) return MRFROMSHORT( TRUE );
        if( ( SHORT1FROMMP( mp1 ) & KC_VIRTUALKEY ) && SHORT2FROMMP( mp2 ) == VK_F5 ) group_over();
        else {
            /* Before the click that activates the system-modal frame. */
            if( group == 0 && chars[1] == 0 ) check( "nobody is told", told[0] + told[1], 0 );
            chars[i]++;
        }
        return MRFROMSHORT( TRUE );
    case WM_ENABLE:
    case WM_ACTIVATE:
        told[i]++;
        break;
    case WM_TIMER:
        WinStopTimer( hab, hwnd, TIMER_ID );
        check( "nothing of it was queued", clicks[0] + chars[0], 0 );
        check( "input was off", WinEnablePhysInput( HWND_DESKTOP, TRUE ), FALSE );
        clear();
        return 0;
    case WM_ERASEBACKGROUND:
        return MRFROMSHORT( TRUE );
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static void make( int i, LONG x )
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;

    frames[i] = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PCSZ)"SysModal", (PCSZ)"Modal", 0, NULLHANDLE, 1 + i, &clients[i] );
    WinSetWindowPos( frames[i], NULLHANDLE, x, 100, 250, 200, SWP_SIZE | SWP_MOVE | SWP_SHOW );
}

static void drain( void )
{
    QMSG qmsg;

    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

static void states( void )
{
    HWND child;

    check( "no system-modal window", WinQuerySysModalWindow( HWND_DESKTOP ) == NULLHANDLE, TRUE );
    check( "the desktop is none", WinSetSysModalWindow( HWND_DESKTOP, HWND_DESKTOP ), FALSE );
    check( "its error", error(), PMERR_INVALID_HWND );
    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    check( "WinSetSysModalWindow", WinSetSysModalWindow( HWND_DESKTOP, frames[0] ), TRUE );
    check( "WinQuerySysModalWindow", WinQuerySysModalWindow( HWND_DESKTOP ) == frames[0], TRUE );
    check( "the other is not disabled", WinIsWindowEnabled( frames[1] ), TRUE );
    check( "WinSetFocus to it", WinSetFocus( HWND_DESKTOP, clients[1] ), FALSE );
    check( "its error", error(), PMERR_CANNOT_SET_FOCUS );
    check( "WinSetFocus inside", WinSetFocus( HWND_DESKTOP, clients[0] ), TRUE );
    check( "WinSetActiveWindow to the other", WinSetActiveWindow( HWND_DESKTOP, frames[1] ), TRUE );
    check( "makes that the system-modal one", WinQuerySysModalWindow( HWND_DESKTOP ) == frames[1], TRUE );
    child = WinCreateWindow( clients[1], (PCSZ)"SysModal", (PCSZ)"", WS_VISIBLE, 0, 0, 10, 10, clients[1], HWND_TOP, 9, NULL, NULL );
    WinSetSysModalWindow( HWND_DESKTOP, child );
    WinDestroyWindow( child );
    check( "it ends with its window", WinQuerySysModalWindow( HWND_DESKTOP ) == NULLHANDLE, TRUE );
}

static void queue( void )
{
    MQINFO info;
    PTIB   ptib;
    PPIB   ppib;
    QMSG   qmsg;

    DosGetInfoBlocks( &ptib, &ppib );
    memset( &info, 0xAA, sizeof info );
    check( "WinQueryQueueInfo", WinQueryQueueInfo( hmq, &info, sizeof info ), TRUE );
    check( "its size", info.cb, sizeof info );
    check( "its process", info.pid, ppib->pib_ulpid );
    check( "its thread", info.tid, ptib->tib_ptib2->tib2_ultid );
    check( "the messages it holds", info.cmsgs > 0, TRUE );
    check( "reserved", info.pReserved == NULL, TRUE );
    memset( &info, 0xAA, sizeof info );
    WinQueryQueueInfo( HMQ_CURRENT, &info, sizeof( ULONG ) );
    check( "no more than asked for", info.cb == sizeof info && info.pid == 0xAAAAAAAAUL, TRUE );
    check( "no queue", WinQueryQueueInfo( (HMQ)0x7777, &info, sizeof info ), FALSE );
    check( "its error", error(), PMERR_INVALID_HMQ );

    WinPostQueueMsg( hmq, WM_QUIT, 0, 0 );
    WinPostQueueMsg( hmq, WM_USER + 5, 0, 0 );
    check( "WinCancelShutdown", WinCancelShutdown( hmq, FALSE ), TRUE );
    check( "no WM_QUIT waits", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_QUIT, WM_QUIT, PM_REMOVE ), FALSE );
    check( "the others do", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_USER + 5, WM_USER + 5, PM_REMOVE ), TRUE );
}

static void keys( void )
{
    static BYTE table[KEYS];
    LONG state;

    check( "the table is read", WinSetKeyboardStateTable( HWND_DESKTOP, table, FALSE ), TRUE );
    check( "a key is up", table[VK_F9], 0 );
    table[VK_F9] = 0x81;
    check( "the table is set", WinSetKeyboardStateTable( HWND_DESKTOP, table, TRUE ), TRUE );
    state = WinGetKeyState( HWND_DESKTOP, VK_F9 );
    check( "WinGetKeyState: down and toggled", (ULONG)state & 0x8001, 0x8001 );
    check( "the keyboard itself", (ULONG)WinGetPhysKeyState( HWND_DESKTOP, 0x43 ) & 0x8000, 0 );
    memset( table, 0, sizeof table );
    WinSetKeyboardStateTable( HWND_DESKTOP, table, FALSE );
    check( "and as it was set", table[VK_F9], 0x81 );
    table[VK_F9] = 0;
    WinSetKeyboardStateTable( HWND_DESKTOP, table, TRUE );
}

static BOOL EXPENTRY ControlHook( HAB h, LONG context, HWND hwnd, PSZ name, ULONG cls, LONG control, PBOOL success )
{
    (void)h; (void)hwnd; (void)name; (void)cls;
    hook_context = (ULONG)context;
    hook_control = (ULONG)control;
    *success = hook_says;
    return FALSE;
}

static void modes( void )
{
    check( "WinSetMsgMode without a hook", WinSetMsgMode( hab, (PCSZ)"SysModal", SMD_DELAYED ), FALSE );
    WinSetHook( hab, HMQ_CURRENT, HK_MSGCONTROL, (PFN)ControlHook, NULLHANDLE );
    check( "with one", WinSetMsgMode( hab, (PCSZ)"SysModal", SMD_DELAYED ), TRUE );
    check( "which is told", hook_context == MCHK_MSGMODE && hook_control == SMD_DELAYED, TRUE );
    check( "WinSetSynchroMode", WinSetSynchroMode( hab, SSM_MIXED ), TRUE );
    check( "is told too", hook_context == MCHK_SYNCHRONISATION && hook_control == SSM_MIXED, TRUE );
    hook_says = FALSE;
    check( "the hook says no", WinSetSynchroMode( hab, SSM_MIXED ), FALSE );
    check( "no such mode", WinSetMsgMode( hab, (PCSZ)"SysModal", 9 ), FALSE );
    WinReleaseHook( hab, HMQ_CURRENT, HK_MSGCONTROL, (PFN)ControlHook, NULLHANDLE );
}

int main( void )
{
    QMSG  qmsg;
    HWND  object;
    ULONG id = MAKEERRORID( SEVERITY_ERROR, PMERR_INVALID_HWND );

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"SysModal", WndProc, 0, 0 );
    make( 0, 40 );
    make( 1, 320 );

    states();
    queue();
    keys();
    modes();
    object = WinQueryObjectWindow( HWND_DESKTOP );
    check( "WinQueryObjectWindow", object != NULLHANDLE && WinIsWindow( hab, object ), TRUE );
    check( "WinSetErrorInfo", WinSetErrorInfo( id, SEI_NOPROMPT ), id );
    check( "is the last error", WinGetLastError( hab ), id );

    /* What the script does, up to F5 each time. */
    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    WinSetFocus( HWND_DESKTOP, clients[0] );
    drain();
    clear();
    WinSetSysModalWindow( HWND_DESKTOP, frames[1] );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    printf( "pm_sysmodal_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frames[0] );
    WinDestroyWindow( frames[1] );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
