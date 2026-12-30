/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_send_test.c - a window's procedure runs on the thread the window
 * belongs to, whoever sends it a message (ADR-0249).
 *
 *   - WinSendMsg, WinSendDlgItemMsg, WinBroadcastMsg and WinSetFocus to
 *     another thread's window: its procedure on its thread, WinInSendMsg
 *     TRUE there, the answer the sender's; a built-in list box too.
 *   - Two threads that send to each other: each runs what is sent to it
 *     while it waits for its answer.
 *   - WinWaitEventSem, WinRequestMutexSem and WinWaitMuxWaitSem run sent
 *     messages and wait on, by the time that is left; private and shared.
 *   - A thread that ends in the procedure, or before it ran it, answers
 *     with 0; a sender that is killed leaves the other thread as it was.
 *   - A signal reaches thread 1 while it waits for an answer; a longjmp
 *     out of a message received meanwhile gives up both.
 *   - A send hook and WinDefWindowProc: the owner gets the message that
 *     the default procedure passes on.
 *
 * Each check is written to stdout:
 *
 *   pm_send_test: <name>: ok
 *   pm_send_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_send_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WINERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <setjmp.h>

#define STACK_SIZE   65536

#define MSG_WHERE    (WM_USER + 1)  /* the thread it runs on */
#define MSG_BACK     (WM_USER + 2)  /* mp1 levels: sends itself to the other window */
#define MSG_END      (WM_USER + 3)  /* the thread ends in the procedure */
#define MSG_SLOW     (WM_USER + 4)  /* works for a while */
#define MSG_FAR      (WM_USER + 5)  /* for the broadcast */
#define MSG_IN_SEND  (WM_USER + 6)
#define MSG_SIGNAL   (WM_USER + 7)  /* signals the program, whose thread 1 waits */
#define MSG_CALL_OUT (WM_USER + 8)  /* sends MSG_LEAVE back */
#define MSG_LEAVE    (WM_USER + 9)  /* left by longjmp */

#define ID_LIST      10
#define ANSWER       4711
#define SENDS        5
#define SEND_EVERY   40             /* ms between the sends of sender() */
#define SHORT_WAIT   400            /* ms: longer than the sends together */
#define LONG_WAIT    10000

static HAB  hab;
static HWND frame, client, child;
static HWND far_window, far_list;   /* the second thread's */
static TID  main_tid, far_tid;
static HEV  far_ready;
static int  n_checks, n_passed;
static LONG far_calls, far_wrong;   /* messages, and those on a wrong thread */
static LONG near_calls, near_wrong;
static LONG far_broadcasts, near_broadcasts, far_focus, far_focus_tid, owner_keys, child_keys;
static USHORT owner_key;
static volatile LONG n_signals;
static LONG left_answer = -1;
static jmp_buf out;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *name, LONG got, LONG want )
{
    char line[200];
    n_checks++;
    if( got == want ) n_passed++;
    if( got == want ) sprintf( line, "pm_send_test: %s: ok\r\n", name );
    else sprintf( line, "pm_send_test: %s: FAIL got %ld want %ld\r\n", name, (long)got, (long)want );
    write_stdout( line );
}

static TID this_thread( void )
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks( &tib, &pib );
    return tib->tib_ptib2->tib2_ultid;
}

/* ---------- the procedures ---------- */

/* The part of both procedures: `other` is the other thread's window. */
static MRESULT common( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2, HWND other )
{
    LONG levels = LONGFROMMP( mp1 );
    switch( msg ) {
    case MSG_WHERE:
        return MRFROMLONG( this_thread() );
    case MSG_IN_SEND:
        return MRFROMLONG( WinInSendMsg( WinQueryAnchorBlock( hwnd ) ) );
    case MSG_BACK:
        /* The levels gone through, told by who answered. */
        if( levels == 0 ) return MRFROMLONG( 0 );
        return MRFROMLONG( 1 + LONGFROMMR( WinSendMsg( other, MSG_BACK, MPFROMLONG( levels - 1 ), mp2 ) ) );
    }
    return MRFROMLONG( 0 );
}

static MRESULT EXPENTRY FarProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg >= WM_USER ) {
        far_calls++;
        if( this_thread() != far_tid ) far_wrong++;
    }
    switch( msg ) {
    case MSG_WHERE:
    case MSG_BACK:
    case MSG_IN_SEND:
        return common( hwnd, msg, mp1, mp2, client );
    case MSG_END:
        DosExit( EXIT_THREAD, 0 );
        return 0;
    case MSG_SLOW:
        DosSleep( 200 );
        return MRFROMLONG( ANSWER );
    case MSG_SIGNAL: {
        PTIB tib;
        PPIB pib;
        int  k;
        DosGetInfoBlocks( &tib, &pib );
        DosSendSignalException( pib->pib_ulpid, XCPT_SIGNAL_INTR );
        for( k = 0; k < 250 && !n_signals; k++ ) DosSleep( 20 );
        return MRFROMLONG( n_signals );
    }
    case MSG_CALL_OUT:
        left_answer = LONGFROMMR( WinSendMsg( client, MSG_LEAVE, 0, 0 ) );
        return MRFROMLONG( ANSWER );
    case MSG_FAR:
        far_broadcasts++;
        return 0;
    case WM_SETFOCUS:
        if( SHORT1FROMMP( mp2 ) ) { far_focus++; far_focus_tid = this_thread(); }
        break;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY NearProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg >= WM_USER ) {
        near_calls++;
        if( this_thread() != main_tid ) near_wrong++;
    }
    switch( msg ) {
    case MSG_WHERE:
    case MSG_BACK:
    case MSG_IN_SEND:
        return common( hwnd, msg, mp1, mp2, far_window );
    case MSG_LEAVE:
        longjmp( out, 1 );
    case MSG_FAR:
        near_broadcasts++;
        return 0;
    case WM_CHAR:
        if( hwnd == client ) { owner_keys++; owner_key = SHORT1FROMMP( mp2 ); return MRFROMLONG( TRUE ); }
        child_keys++;
        break;                      /* to its owner, by the default */
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static ULONG APIENTRY on_signal( PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                                 PCONTEXTRECORD ctx, PVOID unused )
{
    (void)reg; (void)ctx; (void)unused;
    if( rep->ExceptionNum != XCPT_SIGNAL ) return XCPT_CONTINUE_SEARCH;
    n_signals++;
    return XCPT_CONTINUE_EXECUTION;
}

static VOID EXPENTRY SendHook( HAB h, PSMHSTRUCT psmh, BOOL fInterTask )
{
    (void)h; (void)psmh; (void)fInterTask;
}

/* ---------- threads ---------- */

static void APIENTRY far_thread( ULONG unused )
{
    HAB  h = WinInitialize( 0 );
    HMQ  q = WinCreateMsgQueue( h, 0 );
    QMSG m;
    (void)unused;

    far_tid = this_thread();
    far_window = WinCreateWindow( HWND_DESKTOP, "FarClass", "", WS_VISIBLE, 0, 0, 100, 100,
                                  NULLHANDLE, HWND_BOTTOM, 1, NULL, NULL );
    far_list = WinCreateWindow( far_window, WC_LISTBOX, "", WS_VISIBLE, 0, 0, 80, 80,
                                far_window, HWND_TOP, ID_LIST, NULL, NULL );
    DosPostEventSem( far_ready );
    while( WinGetMsg( h, &m, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( h, &m );
    WinDestroyWindow( far_window );
    WinDestroyMsgQueue( q );
}

static BOOL start_far( void )
{
    TID   tid;
    ULONG posts;
    DosResetEventSem( far_ready, &posts );
    if( DosCreateThread( &tid, (PFNTHREAD)far_thread, 0, 0, STACK_SIZE ) != NO_ERROR ) return FALSE;
    return WinWaitEventSem( far_ready, LONG_WAIT ) == NO_ERROR;
}

/* Sends SENDS messages to the main window, then gives the semaphore. */
static HEV  post_event;             /* 0: none */
static LONG sender_answers;
static void APIENTRY sender( ULONG unused )
{
    HAB h = WinInitialize( 0 );
    HMQ q = WinCreateMsgQueue( h, 0 );
    int k;
    (void)unused;
    for( k = 0; k < SENDS; k++ ) {
        DosSleep( SEND_EVERY );
        if( (TID)LONGFROMMR( WinSendMsg( client, MSG_WHERE, 0, 0 ) ) == main_tid ) sender_answers++;
    }
    if( post_event ) DosPostEventSem( post_event );
    WinDestroyMsgQueue( q );
}

static TID start_sender( HEV post )
{
    TID tid = 0;
    post_event = post;
    sender_answers = 0;
    DosCreateThread( &tid, (PFNTHREAD)sender, 0, 0, STACK_SIZE );
    return tid;
}

/* Holds the mutex until its sends are done. */
static HMTX held;
static HEV  is_held;
static void APIENTRY holder( ULONG arg )
{
    DosRequestMutexSem( held, SEM_INDEFINITE_WAIT );
    DosPostEventSem( is_held );
    sender( arg );
    DosReleaseMutexSem( held );
}

/* Sends a message that takes a while, and is killed meanwhile. */
static LONG killed_went_on;
static void APIENTRY killed_sender( ULONG unused )
{
    HAB h = WinInitialize( 0 );
    (void)unused;
    WinCreateMsgQueue( h, 0 );
    WinSendMsg( far_window, MSG_SLOW, 0, 0 );
    killed_went_on = 1;
}

/* ---------- the checks ---------- */

static LONG error_of( void ) { return ERRORIDERROR( WinGetLastError( hab ) ); }

static void send_checks( void )
{
    char text[16] = "";

    check( "WinSendMsg to another thread's window runs there",
           LONGFROMMR( WinSendMsg( far_window, MSG_WHERE, 0, 0 ) ), (LONG)far_tid );
    check( "... which is not this thread", far_tid != main_tid, TRUE );
    check( "WinInSendMsg TRUE there", LONGFROMMR( WinSendMsg( far_window, MSG_IN_SEND, 0, 0 ) ), TRUE );
    check( "... FALSE for this thread's own window", LONGFROMMR( WinSendMsg( client, MSG_IN_SEND, 0, 0 ) ), FALSE );
    check( "a list box of the other thread takes an item",
           LONGFROMMR( WinSendMsg( far_list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Item" ) ) ), 0 );
    check( "WinSendDlgItemMsg reaches it",
           LONGFROMMR( WinSendDlgItemMsg( far_window, ID_LIST, LM_QUERYITEMCOUNT, 0, 0 ) ), 1 );
    WinSendMsg( far_list, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( text ) ), MPFROMP( text ) );
    check( "... and gives its text", strcmp( text, "Item" ), 0 );
    check( "threads that send to each other both go on",
           LONGFROMMR( WinSendMsg( far_window, MSG_BACK, MPFROMLONG( 9 ), 0 ) ), 9 );
    check( "WinBroadcastMsg(BMSG_SEND)", WinBroadcastMsg( HWND_DESKTOP, MSG_FAR, 0, 0, BMSG_SEND | BMSG_DESCENDANTS ), TRUE );
    check( "... reached the other thread's window once", far_broadcasts, 1 );
    check( "... and this thread's", near_broadcasts > 0, TRUE );
    WinSetFocus( HWND_DESKTOP, far_window );
    check( "WM_SETFOCUS runs on the other thread", far_focus > 0 && far_focus_tid == (LONG)far_tid, TRUE );
    WinSetFocus( HWND_DESKTOP, client );
}

static void wait_checks( BOOL shared )
{
    ULONG     attr = shared ? DC_SEM_SHARED : 0;
    ULONG     posts, began, now, user = 0;
    HEV       event = 0;
    HMUX      mux = 0;
    SEMRECORD rec[1];
    TID       tid;
    const char *kind = shared ? "shared" : "private";
    char      name[100];

#define NAMED( s ) ( sprintf( name, "%s (%s)", s, kind ), name )
    DosCreateEventSem( NULL, &event, attr, FALSE );
    tid = start_sender( event );
    check( NAMED( "WinWaitEventSem ends with the post" ), WinWaitEventSem( event, LONG_WAIT ), NO_ERROR );
    check( NAMED( "... the messages sent meanwhile ran here" ), sender_answers, SENDS );
    DosWaitThread( &tid, DCWW_WAIT );

    DosResetEventSem( event, &posts );
    tid = start_sender( 0 );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &began, sizeof( began ) );
    check( NAMED( "WinWaitEventSem times out" ), WinWaitEventSem( event, SHORT_WAIT ), ERROR_TIMEOUT );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof( now ) );
    check( NAMED( "... by its own time, not each message's" ), now - began >= SHORT_WAIT - 20 && now - began < 3 * SHORT_WAIT, TRUE );
    check( NAMED( "... the messages ran" ), sender_answers, SENDS );
    DosWaitThread( &tid, DCWW_WAIT );

    DosCreateMutexSem( NULL, &held, attr, FALSE );
    DosResetEventSem( is_held, &posts );
    post_event = 0;
    sender_answers = 0;
    DosCreateThread( &tid, (PFNTHREAD)holder, 0, 0, STACK_SIZE );
    DosWaitEventSem( is_held, LONG_WAIT );
    check( NAMED( "WinRequestMutexSem gets it" ), WinRequestMutexSem( held, LONG_WAIT ), NO_ERROR );
    check( NAMED( "... the messages of its owner ran" ), sender_answers, SENDS );
    check( NAMED( "... and it is this thread's" ), DosReleaseMutexSem( held ), NO_ERROR );
    DosWaitThread( &tid, DCWW_WAIT );
    DosCloseMutexSem( held );

    DosResetEventSem( event, &posts );
    rec[0].hsemCur = (HSEM)event;
    rec[0].ulUser = ANSWER;
    DosCreateMuxWaitSem( NULL, &mux, 1, rec, attr | DCMW_WAIT_ANY );
    tid = start_sender( event );
    check( NAMED( "WinWaitMuxWaitSem ends with the post" ), WinWaitMuxWaitSem( mux, LONG_WAIT, &user ), NO_ERROR );
    check( NAMED( "... with its record" ), user, ANSWER );
    check( NAMED( "... the messages ran" ), sender_answers, SENDS );
    DosWaitThread( &tid, DCWW_WAIT );
    DosCloseMuxWaitSem( mux );
    DosCloseEventSem( event );
}

static void hook_checks( void )
{
    check( "WinSetHook(HK_SENDMSG)", WinSetHook( hab, HMQ_CURRENT, HK_SENDMSG, (PFN)SendHook, NULLHANDLE ), TRUE );
    owner_keys = child_keys = 0;
    check( "a key the child leaves to the default procedure",
           LONGFROMMR( WinSendMsg( child, WM_CHAR, MPFROM2SHORT( KC_CHAR, 1 ), MPFROM2SHORT( 'k', 0 ) ) ), TRUE );
    check( "... comes to the child once", child_keys, 1 );
    check( "... then to its owner", owner_keys == 1 && owner_key == 'k', TRUE );
    check( "a send across threads, with the hook",
           LONGFROMMR( WinSendMsg( far_window, MSG_BACK, MPFROMLONG( 3 ), 0 ) ), 3 );
    WinReleaseHook( hab, HMQ_CURRENT, HK_SENDMSG, (PFN)SendHook, NULLHANDLE );
}

static void leave_checks( void )
{
    EXCEPTIONREGISTRATIONRECORD rec;
    volatile int returned = 0;

    memset( &rec, 0, sizeof( rec ) );
    rec.ExceptionHandler = on_signal;
    DosSetExceptionHandler( &rec );
    check( "a signal is handled while thread 1 waits for an answer",
           LONGFROMMR( WinSendMsg( far_window, MSG_SIGNAL, 0, 0 ) ), 1 );
    DosUnsetExceptionHandler( &rec );

    if( !setjmp( out ) ) {
        WinSendMsg( far_window, MSG_CALL_OUT, 0, 0 );
        returned = 1;
    }
    check( "a longjmp out of a message received while waiting", returned, 0 );
    check( "... both threads answer still", LONGFROMMR( WinSendMsg( far_window, MSG_BACK, MPFROMLONG( 3 ), 0 ) ), 3 );
    check( "... and the message left was answered 0", left_answer, 0 );
}

static void end_checks( void )
{
    TID  tid;
    LONG calls;

    DosCreateThread( &tid, (PFNTHREAD)killed_sender, 0, 0, STACK_SIZE );
    DosSleep( 80 );
    check( "a thread waiting for its answer is killed", DosKillThread( tid ), NO_ERROR );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "... it never went on", killed_went_on, 0 );
    check( "... and the other thread still answers", LONGFROMMR( WinSendMsg( far_window, MSG_SLOW, 0, 0 ) ), ANSWER );

    error_of();
    check( "a thread that ends in the procedure answers 0", LONGFROMMR( WinSendMsg( far_window, MSG_END, 0, 0 ) ), 0 );
    check( "... PMERR_INVALID_HWND", error_of(), PMERR_INVALID_HWND );
    tid = far_tid;
    DosWaitThread( &tid, DCWW_WAIT );
    calls = far_calls;
    check( "a send to its window after it", LONGFROMMR( WinSendMsg( far_window, MSG_WHERE, 0, 0 ) ), 0 );
    check( "... is refused", error_of(), PMERR_INVALID_HWND );
    check( "... and runs nowhere", far_calls, calls );

    /* A WM_QUIT before the message: the thread leaves its loop and ends. */
    check( "the thread again", start_far(), TRUE );
    tid = far_tid;
    WinPostMsg( far_window, WM_QUIT, 0, 0 );
    WinSendMsg( far_window, MSG_SLOW, 0, 0 );
    check( "a send to a thread about to end comes back", DosWaitThread( &tid, DCWW_WAIT ) == NO_ERROR
                                                         || DosWaitThread( &tid, DCWW_WAIT ) == ERROR_INVALID_THREADID, TRUE );
    check( "no message ran on another thread than its window's", far_wrong + near_wrong, 0 );
}

int main( void )
{
    HMQ   hmq;
    ULONG fl = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_BORDER;
    char  line[80];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    main_tid = this_thread();
    WinRegisterClass( hab, "NearClass", NearProc, 0, 0 );
    WinRegisterClass( hab, "FarClass", FarProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fl, "NearClass", "Sends", 0, NULLHANDLE, 0, &client );
    child = WinCreateWindow( client, "NearClass", "", WS_VISIBLE, 0, 0, 50, 50, client, HWND_TOP, 5, NULL, NULL );
    DosCreateEventSem( NULL, &far_ready, 0, FALSE );
    DosCreateEventSem( NULL, &is_held, 0, FALSE );

    check( "a second thread with a window", start_far(), TRUE );
    send_checks();
    wait_checks( FALSE );
    wait_checks( TRUE );
    hook_checks();
    leave_checks();
    end_checks();

    sprintf( line, "pm_send_test: done %d/%d\r\n", n_passed, n_checks );
    write_stdout( line );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
