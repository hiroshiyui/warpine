/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_queue_test.c - what a message queue does with what is in it
 * (ADR-0249).
 *
 *   - WM_SEM1 to WM_SEM4 are merged and read in their places among the
 *     other messages.
 *   - A message has the time it was posted at.
 *   - A stopped timer sends nothing more.
 *   - WM_TRANSLATEACCEL: the window and its frame may take a key before it
 *     becomes a command; the accelerator tables of a window and a queue; a
 *     disabled menu item's key.
 *   - WinCheckInput makes a thread that waits ask its message-input hook.
 *   - A hook PM would never call is refused; calls without a QMSG take no
 *     message; WinQueryWindow among the main windows; the default for
 *     WM_DDE_INITIATE frees the DDEINIT; a broadcast to a full queue.
 *
 * Each check is written to stdout:
 *
 *   pm_queue_test: <name>: ok
 *   pm_queue_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_queue_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINDDE
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define STACK_SIZE  65536
#define ID_CMD      300
#define ID_QUEUE    301
#define MSG_KEPT    (WM_USER + 7)

static int   n_checks, n_passed;
static HAB   hab;
static HMQ   hmq;
static HWND  hwndClient, hwndFrame;
static PFNWP pfnFrame;

/* What the client and the subclassed frame do with WM_TRANSLATEACCEL. */
static enum { PASS, KEEP, CHANGE } client_does;
static enum { DEFAULT, SAY_NO } frame_does;
static int   n_client, n_frame;
static void *pvInit;            /* the last WM_DDE_INITIATE's */
static volatile int input_there;
static HACCEL other_queue_table;

static void check( const char *name, ULONG got, ULONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_queue_test: %s: ok\n", name );
    } else {
        printf( "pm_queue_test: %s: FAIL got %lu want %lu\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static void check_text( const char *name, const char *got, const char *want )
{
    n_checks++;
    if( strcmp( got, want ) == 0 ) {
        n_passed++;
        printf( "pm_queue_test: %s: ok\n", name );
    } else {
        printf( "pm_queue_test: %s: FAIL got %s want %s\n", name, got, want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    PQMSG pqmsg;

    switch( msg ) {
    case WM_TRANSLATEACCEL:
        n_client++;
        if( client_does == PASS ) return (MRESULT)FALSE;
        if( client_does == CHANGE ) {
            pqmsg = (PQMSG)PVOIDFROMMP( mp1 );
            pqmsg->msg = MSG_KEPT;
            pqmsg->mp1 = MPFROMLONG( 77 );
        }
        return (MRESULT)TRUE;
    case WM_DDE_INITIATE:
        pvInit = PVOIDFROMMP( mp2 );
        break;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY FrameProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_TRANSLATEACCEL ) {
        n_frame++;
        if( frame_does == SAY_NO ) return (MRESULT)FALSE;
    }
    return pfnFrame( hwnd, msg, mp1, mp2 );
}

static void empty_queue( void )
{
    QMSG qmsg;
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

/* The order all kinds of messages are read in. */
static void check_order( void )
{
    QMSG qmsg;
    char told[128] = "";
    int  n;

    empty_queue();
    WinStartTimer( hab, hwndClient, 1, 10 );
    DosSleep( 60 );
    WinPostMsg( hwndClient, WM_SEM4, MPFROMLONG( 1 ), 0 );
    WinPostMsg( hwndClient, WM_SEM3, MPFROMLONG( 1 ), 0 );
    WinPostMsg( hwndClient, WM_SEM2, MPFROMLONG( 1 ), 0 );
    WinPostMsg( hwndClient, WM_USER, 0, 0 );
    WinPostMsg( hwndClient, WM_SEM1, MPFROMLONG( 1 ), 0 );
    WinPostMsg( hwndFrame, WM_SEM1, MPFROMLONG( 8 ), 0 );
    WinPostMsg( hwndClient, WM_SEM1, MPFROMLONG( 4 ), 0 );
    WinInvalidateRect( hwndClient, NULL, FALSE );
    for( n = 0; n < 12 && strstr( told, "S4" ) == NULL; n++ ) {
        const char *what = "?";
        if( !WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) break;
        switch( qmsg.msg ) {
        case WM_SEM1: what = qmsg.hwnd == hwndFrame ? "F1" : LONGFROMMP( qmsg.mp1 ) == 5 ? "S1" : "S1?"; break;
        case WM_SEM2: what = "S2"; break;
        case WM_SEM3: what = "S3"; break;
        case WM_SEM4: what = "S4"; break;
        case WM_USER: what = "U"; break;
        case WM_PAINT: what = "P"; break;
        case WM_TIMER: what = "T"; WinStopTimer( hab, hwndClient, 1 ); break;
        }
        /* (The frame may have to be painted too.) */
        if( !( qmsg.msg == WM_PAINT && strstr( told, "P" ) ) ) strcat( strcat( told, told[0] ? " " : "" ), what );
        WinDispatchMsg( hab, &qmsg );
    }
    check_text( "the order of a queue", told, "S1 F1 U S2 P S3 T S4" );
}

static void check_times( void )
{
    QMSG  first, second;
    ULONG before;

    empty_queue();
    before = WinGetCurrentTime( hab );
    WinPostMsg( hwndClient, WM_USER, 0, 0 );
    DosSleep( 300 );
    WinPeekMsg( hab, &first, NULLHANDLE, WM_USER, WM_USER, PM_NOREMOVE );
    DosSleep( 30 );
    WinPeekMsg( hab, &second, NULLHANDLE, WM_USER, WM_USER, PM_REMOVE );
    check( "a message has the time it was posted at", first.time - before < 200, TRUE );
    check( "and has it each time it is read", first.time == second.time, TRUE );
    check( "WinQueryMsgTime", WinQueryMsgTime( hab ) == first.time, TRUE );
}

static void check_timers( void )
{
    QMSG qmsg;

    empty_queue();
    WinStartTimer( hab, hwndClient, 2, 10 );
    DosSleep( 60 );
    check( "WinStopTimer", WinStopTimer( hab, hwndClient, 2 ), TRUE );
    check( "nothing comes of a stopped timer", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_TIMER, WM_TIMER, PM_REMOVE ), FALSE );
    check( "WinStopTimer of none", WinStopTimer( hab, hwndClient, 2 ), FALSE );
}

/* The message F5, posted, is read as. */
static ULONG key_read( PQMSG pqmsg )
{
    empty_queue();
    n_client = n_frame = 0;
    WinPostMsg( hwndClient, WM_CHAR, MPFROM2SHORT( KC_VIRTUALKEY, 1 ), MPFROM2SHORT( 0, VK_F5 ) );
    if( !WinGetMsg( hab, pqmsg, NULLHANDLE, 0, 0 ) ) return 0;
    return pqmsg->msg;
}

static HACCEL table_of( USHORT cmd )
{
    ACCELTABLE t;
    memset( &t, 0, sizeof t );
    t.cAccel = 1;
    t.codepage = 850;
    t.aaccel[0].fs = AF_VIRTUALKEY;
    t.aaccel[0].key = VK_F5;
    t.aaccel[0].cmd = cmd;
    return WinCreateAccelTable( hab, &t );
}

static void APIENTRY other_queue( ULONG ul )
{
    HAB  h = WinInitialize( 0 );
    HMQ  q = WinCreateMsgQueue( h, 0 );
    (void)ul;
    other_queue_table = WinQueryAccelTable( h, NULLHANDLE );
    WinDestroyMsgQueue( q );
    WinTerminate( h );
}

static void check_accelerators( void )
{
    HACCEL   mine = table_of( ID_CMD ), queue = table_of( ID_QUEUE );
    QMSG     qmsg;
    HWND     hwndMenu;
    MENUITEM item;
    TID      tid;

    check( "WM_SETACCELTABLE", LONGFROMMR( WinSendMsg( hwndFrame, WM_SETACCELTABLE, MPFROMLONG( mine ), 0 ) ), TRUE );
    check( "WM_QUERYACCELTABLE", (ULONG)LONGFROMMR( WinSendMsg( hwndFrame, WM_QUERYACCELTABLE, 0, 0 ) ) == (ULONG)mine, TRUE );
    client_does = PASS;
    check( "a key becomes a command", key_read( &qmsg ) == WM_COMMAND && SHORT1FROMMP( qmsg.mp1 ) == ID_CMD, TRUE );
    check( "the window was asked first", n_client, 1 );
    client_does = KEEP;
    check( "a window keeps the key", key_read( &qmsg ), WM_CHAR );
    client_does = CHANGE;
    check( "a window makes another message of it", key_read( &qmsg ) == MSG_KEPT && LONGFROMMP( qmsg.mp1 ) == 77, TRUE );
    client_does = PASS;

    pfnFrame = WinSubclassWindow( hwndFrame, FrameProc );
    check( "a subclassed frame that leaves it to PM", key_read( &qmsg ), WM_COMMAND );
    check( "both were asked", n_client * 10 + n_frame, 11 );
    frame_does = SAY_NO;
    check( "a frame that will have no accelerators", key_read( &qmsg ), WM_CHAR );
    frame_does = DEFAULT;
    WinSubclassWindow( hwndFrame, pfnFrame );

    /* WinTranslateAccel with no table named takes the window's. */
    memset( &qmsg, 0, sizeof qmsg );
    qmsg.hwnd = hwndClient;
    qmsg.msg = WM_CHAR;
    qmsg.mp1 = MPFROM2SHORT( KC_VIRTUALKEY, 1 );
    qmsg.mp2 = MPFROM2SHORT( 0, VK_F5 );
    check( "WinTranslateAccel with the current table",
           WinTranslateAccel( hab, hwndFrame, NULLHANDLE, &qmsg ) && qmsg.msg == WM_COMMAND, TRUE );

    /* The menu item with the command, disabled. */
    hwndMenu = WinCreateWindow( hwndFrame, WC_MENU, (PSZ)"", MS_ACTIONBAR | WS_VISIBLE, 0, 0, 0, 0, hwndFrame, HWND_TOP,
                                FID_MENU, NULL, NULL );
    memset( &item, 0, sizeof item );
    item.iPosition = MIT_END;
    item.afStyle = MIS_TEXT;
    item.id = ID_CMD;
    WinSendMsg( hwndMenu, MM_INSERTITEM, MPFROMP( &item ), MPFROMP( "Do it" ) );
    check( "an enabled item's key", key_read( &qmsg ), WM_COMMAND );
    WinSendMsg( hwndMenu, MM_SETITEMATTR, MPFROM2SHORT( ID_CMD, TRUE ), MPFROM2SHORT( MIA_DISABLED, MIA_DISABLED ) );
    check( "a disabled item's key", key_read( &qmsg ), WM_NULL );
    WinDestroyWindow( hwndMenu );

    /* Each queue has a table of its own. */
    WinSetAccelTable( hab, NULLHANDLE, hwndFrame );
    WinSetAccelTable( hab, queue, NULLHANDLE );
    check( "the queue's table", key_read( &qmsg ) == WM_COMMAND && SHORT1FROMMP( qmsg.mp1 ) == ID_QUEUE, TRUE );
    other_queue_table = queue;
    DosCreateThread( &tid, (PFNTHREAD)other_queue, 0, 0, STACK_SIZE );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "another queue has none", other_queue_table == NULLHANDLE, TRUE );
    WinSetAccelTable( hab, NULLHANDLE, NULLHANDLE );
}

static BOOL EXPENTRY MsgInputHook( HAB h, PQMSG pq, BOOL fSkip, PBOOL pfNoRecord )
{
    (void)h; (void)pfNoRecord;
    if( fSkip ) return TRUE;
    if( !input_there ) return FALSE;
    input_there = FALSE;
    pq->msg = WM_CHAR;
    pq->mp1 = MPFROM2SHORT( KC_VIRTUALKEY, 1 );
    pq->mp2 = MPFROM2SHORT( 0, VK_F9 );
    return TRUE;
}

static void APIENTRY simulates( ULONG ul )
{
    HAB h = WinInitialize( 0 );
    (void)ul;
    DosSleep( 200 );
    input_there = TRUE;
    WinCheckInput( h );
    DosSleep( 4000 );
    WinPostMsg( hwndClient, WM_USER, 0, 0 );
    WinTerminate( h );
}

static void check_input_hook( void )
{
    QMSG qmsg;
    TID  tid;

    check( "WinCheckInput", WinCheckInput( hab ), TRUE );
    empty_queue();
    WinSetActiveWindow( HWND_DESKTOP, hwndFrame );
    WinSetHook( hab, HMQ_CURRENT, HK_MSGINPUT, (PFN)MsgInputHook, NULLHANDLE );
    empty_queue();
    DosCreateThread( &tid, (PFNTHREAD)simulates, 0, 0, STACK_SIZE );
    do {
        WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 );
    } while( qmsg.msg != WM_CHAR && qmsg.msg != WM_USER );
    check( "a waiting thread asks its hook again", qmsg.msg, WM_CHAR );
    WinReleaseHook( hab, HMQ_CURRENT, HK_MSGINPUT, (PFN)MsgInputHook, NULLHANDLE );
}

static void check_small( void )
{
    QMSG  qmsg;
    HWND  hwndNew;
    ULONG fl = FCF_TITLEBAR, cb = 1, flAttr = 0, n;

    check( "WinSetHook(HK_LOADER), never called", WinSetHook( hab, HMQ_CURRENT, HK_LOADER, (PFN)MsgInputHook, NULLHANDLE ), FALSE );

    empty_queue();
    WinPostMsg( hwndClient, WM_USER, 0, 0 );
    check( "WinPeekMsg without a QMSG", WinPeekMsg( hab, NULL, NULLHANDLE, 0, 0, PM_REMOVE ), FALSE );
    check( "takes no message", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_USER, WM_USER, PM_REMOVE ), TRUE );
    check( "WinDispatchMsg without a QMSG", LONGFROMMR( WinDispatchMsg( hab, NULL ) ), 0 );

    WinPostMsg( hwndClient, WM_CHAR, MPFROM2SHORT( KC_CHAR, 1 ), MPFROM2SHORT( 'a', 0 ) );
    check( "a posted WM_CHAR is a posted message", WinQueryQueueStatus( HWND_DESKTOP ) & ( QS_KEY | QS_POSTMSG ),
           QS_POSTMSG );

    hwndNew = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, (PSZ)"QueueClient", (PSZ)"Second", 0, NULLHANDLE, 0, NULL );
    WinSetWindowPos( hwndNew, HWND_TOP, 10, 10, 100, 60, SWP_ZORDER | SWP_SIZE | SWP_MOVE | SWP_SHOW );
    check( "QW_TOP of the desktop", WinQueryWindow( HWND_DESKTOP, QW_TOP ) == hwndNew, TRUE );
    check( "QW_NEXT of a main window", WinQueryWindow( hwndNew, QW_NEXT ) == hwndFrame, TRUE );
    check( "QW_PREV of the other", WinQueryWindow( hwndFrame, QW_PREV ) == hwndNew, TRUE );
    WinDestroyWindow( hwndNew );

    WinDdeInitiate( hwndClient, (PSZ)"queue", (PSZ)"test", NULL );
    check( "WM_DDE_INITIATE came", pvInit != NULL, TRUE );
    DosQueryMem( pvInit, &cb, &flAttr );
    check( "and its default freed the DDEINIT", flAttr & PAG_FREE, PAG_FREE );

    empty_queue();
    for( n = 0; n < 200000 && WinPostMsg( hwndClient, WM_USER, 0, 0 ); n++ ) {}
    check( "a broadcast to a full queue", WinBroadcastMsg( HWND_DESKTOP, WM_USER, 0, 0, BMSG_POSTQUEUE ), FALSE );
    empty_queue();
}

int main( void )
{
    ULONG fl = FCF_TITLEBAR | FCF_SIZEBORDER;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)"QueueClient", ClientProc, 0, 0 );
    hwndFrame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, (PSZ)"QueueClient", (PSZ)"Message queue", 0, NULLHANDLE, 0,
                                    &hwndClient );
    WinSetWindowPos( hwndFrame, HWND_TOP, 100, 100, 300, 200, SWP_ACTIVATE | SWP_MOVE | SWP_SIZE | SWP_SHOW );
    check_order();
    check_times();
    check_timers();
    check_accelerators();
    check_input_hook();
    check_small();
    printf( "pm_queue_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( hwndFrame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
