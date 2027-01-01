/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_msg_hook_test.c - PM message calls and hooks under Warpine
 *
 * Exercises:
 *
 *   - WinSetHook / WinReleaseHook for the calling queue (HMQ_CURRENT)
 *   - HK_INPUT: called by WinGetMsg / WinPeekMsg with the QMSG and
 *     PM_REMOVE / PM_NOREMOVE; it can change the message, and TRUE swallows
 *     it (WinGetMsg then returns the next one)
 *   - HK_SENDMSG: called by WinSendMsg with an SMHSTRUCT before the window
 *     procedure; fInterTask for a send from another thread
 *   - HK_MSGFILTER through WinCallMsgFilter
 *   - HK_HELP through WM_HELP and WinDefWindowProc
 *   - HK_DESTROYWINDOW after WM_DESTROY, while the window still exists;
 *     HK_CODEPAGECHANGED after WinSetCp has set the code page;
 *     HK_FINDWORD from WinDrawText(DT_WORDBREAK), which breaks the line
 *     where the hook says
 *   - HK_CHECKMSGFILTER from a message call with a range; HK_MSGINPUT giving
 *     input when nothing waits; HK_WINDOWDC from WinOpenWindowDC and the
 *     window's destruction (round fifty-one)
 *   - WinBroadcastMsg(BMSG_FRAMEONLY) reaching a frame, not its client's
 *     procedure with the frame's handle
 *   - WinInSendMsg in a window procedure sent a message by this thread and
 *     by another thread (while this one waits in WinWaitEventSem)
 *   - WinPostQueueMsg (a message for no window), WinBroadcastMsg
 *     (BMSG_SEND / BMSG_POST / BMSG_DESCENDANTS / BMSG_POSTQUEUE),
 *     WinWaitMsg, WinWaitEventSem, WinRequestMutexSem
 *
 * Each check is written to stdout:
 *
 *   pm_msg_hook_test: <name>: ok
 *   pm_msg_hook_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_msg_hook_test: done <passed>/<total>" when the program
 * ends.
 */
#define INCL_WIN
#define INCL_WINHOOKS
#define INCL_DOSPROCESS
#define INCL_DOSSEMAPHORES
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>

/* Not in the Open Watcom 32-bit <pmwin.h>; PM Reference / 1.x header. */
BOOL APIENTRY WinCallMsgFilter( HAB hab, PQMSG pqmsg, ULONG msgf );
#ifndef HLPM_FRAME
#define HLPM_FRAME  (-1)
#define HLPM_WINDOW (-2)
#define HLPM_MENU   (-3)
#endif

#define MSG_PLAIN     ( WM_USER + 1 )
#define MSG_SWALLOWED ( WM_USER + 2 )
#define MSG_NEXT      ( WM_USER + 3 )
#define MSG_CHANGED   ( WM_USER + 4 )
#define MSG_SENT      ( WM_USER + 10 )
#define MSG_OTHER     ( WM_USER + 11 )
#define MSG_SAME      ( WM_USER + 12 )
#define MSG_QUEUE     ( WM_USER + 20 )
#define MSG_BCAST     ( WM_USER + 30 )
#define MSG_BPOST     ( WM_USER + 31 )
#define MSG_BQUEUE    ( WM_USER + 32 )
#define MSG_WAIT      ( WM_USER + 40 )
#define MSG_FILTER    ( WM_USER + 50 )
#define MSGF_TEST     42
#define FIRST_TEST    WM_USER
#define LAST_TEST     ( WM_USER + 100 )

static HAB   hab;
static HMQ   hmq;
static HWND  frame, client;
static int   n_checks = 0;
static int   n_passed = 0;

/* What the hooks saw. */
static int   input_calls;
static ULONG input_msg, input_fs;
static int   send_calls;
static SMHSTRUCT send_smh;
static BOOL  send_inter;
static int   filter_calls;
static ULONG filter_msg, filter_msgf;
static int   help_calls;
static LONG  help_mode;
static ULONG help_topic, help_subtopic;
static RECTL help_rect;
static BOOL  help_rect_given;

/* What the window procedure saw. */
static int   bcast_calls;
static int   destroy_calls, destroy_msgs;
static HWND  destroy_hwnd;
static BOOL  destroy_alive;
static int   cp_calls;
static ULONG cp_old, cp_new, cp_queried;
static HMQ   cp_hmq;
static int   word_calls;
static ULONG word_cb, word_ich;
static BOOL  word_break = TRUE;
static HWND  bcast_hwnd;
static BOOL  in_send_same = 99, in_send_other = 99;

/* The second thread. */
static HEV   thr_done;
static ULONG thr_result;

/* ---------- output (no libc printf) ---------- */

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
    char  line[160];
    char *p = append_str( line, "pm_msg_hook_test: " );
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
    write_stdout( line );
    n_checks++;
}

/* ---------- hooks ---------- */

/* The check-filter hook: takes MSG_NEXT whatever the range, leaves the
   rest to it. */
static LONG  cmf_calls;
static ULONG cmf_first, cmf_last, cmf_fl, cmf_msg;

static BOOL EXPENTRY CheckFilterHook( HAB h, PQMSG pq, ULONG usFirst, ULONG usLast, ULONG fl )
{
    h = h;
    if( pq->msg < WM_USER ) return FALSE;       /* a WM_PAINT that waits */
    cmf_calls++;
    cmf_msg = pq->msg;
    cmf_first = usFirst;
    cmf_last = usLast;
    cmf_fl = fl;
    return pq->msg == MSG_NEXT;
}

static BOOL EXPENTRY InputHook( HAB h, PQMSG pq, ULONG fs )
{
    (void)h;
    input_calls++;
    input_msg = pq->msg;
    input_fs  = fs;
    if( pq->msg == MSG_SWALLOWED ) return TRUE;
    if( pq->msg == MSG_CHANGED ) pq->mp1 = MPFROMLONG( 99 );
    return FALSE;
}

static VOID EXPENTRY SendHook( HAB h, PSMHSTRUCT psmh, BOOL fInterTask )
{
    (void)h;
    send_calls++;
    send_smh   = *psmh;
    send_inter = fInterTask;
}

static BOOL EXPENTRY FilterHook( HAB h, PQMSG pq, ULONG msgf )
{
    (void)h;
    filter_calls++;
    filter_msg  = pq->msg;
    filter_msgf = msgf;
    return msgf == MSGF_TEST;
}

static BOOL EXPENTRY HelpHook( HAB h, ULONG usMode, ULONG idTopic, ULONG idSubTopic, PRECTL prc )
{
    (void)h;
    help_calls++;
    help_mode     = (SHORT)usMode;
    help_topic    = idTopic;
    help_subtopic = idSubTopic;
    help_rect_given = prc != NULL;
    if( prc != NULL ) help_rect = *prc;
    return TRUE;
}

/* ---------- the window procedure ---------- */

static BOOL EXPENTRY DestroyHook( HAB h, HWND hwnd, ULONG ulReserved )
{
    (void)h; (void)ulReserved;
    destroy_calls++;
    destroy_hwnd  = hwnd;
    destroy_alive = WinIsWindow( hab, hwnd );
    return TRUE;
}

static VOID EXPENTRY CodePageHook( HMQ h, USHORT usOld, USHORT usNew )
{
    cp_calls++;
    cp_hmq     = h;
    cp_old     = usOld;
    cp_new     = usNew;
    cp_queried = WinQueryCp( h );
}

/* Breaks "aaaa bbbb cccc" after its second character. */
static BOOL EXPENTRY FindWordHook( USHORT usCodepage, PSZ pszText, ULONG cb, ULONG ich,
                                   PULONG pichStart, PULONG pichEnd, PULONG pichNext )
{
    (void)usCodepage; (void)pszText;
    word_calls++;
    word_cb  = cb;
    word_ich = ich;
    *pichStart = 2;
    *pichEnd   = 4;
    *pichNext  = 5;
    return word_break;
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_DESTROY:
        destroy_msgs++;
        break;
    case MSG_SENT:
        return MRFROMLONG( LONGFROMMP( mp1 ) + LONGFROMMP( mp2 ) );
    case MSG_SAME:
        in_send_same = WinInSendMsg( hab );
        return 0;
    case MSG_OTHER:
        in_send_other = WinInSendMsg( hab );
        return MRFROMLONG( 7 );
    case MSG_BCAST:
        bcast_calls++;
        bcast_hwnd = hwnd;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* ---------- the second thread ---------- */

static VOID APIENTRY second_thread( ULONG arg )
{
    HAB hab2 = WinInitialize( 0 );
    HMQ hmq2 = WinCreateMsgQueue( hab2, 0 );

    (void)arg;
    thr_result = LONGFROMMR( WinSendMsg( client, MSG_OTHER, 0, 0 ) );
    WinDestroyMsgQueue( hmq2 );
    WinTerminate( hab2 );
    DosPostEventSem( thr_done );
}

/* The message-input hook types "ab", then has no more; 'b' is not to be
   recorded. */
static LONG  mih_next, mih_skips;

static BOOL EXPENTRY MsgInputHook( HAB h, PQMSG pq, BOOL fSkip, PBOOL pfNoRecord )
{
    h = h;
    if( fSkip ) {
        mih_skips++;
        mih_next++;
        return FALSE;
    }
    if( mih_next >= 2 ) return FALSE;
    memset( pq, 0, sizeof( QMSG ) );
    pq->msg = WM_CHAR;
    pq->mp1 = MPFROMSH2CH( KC_CHAR, 1, 0 );
    pq->mp2 = MPFROM2SHORT( "ab"[mih_next], 0 );
    *pfNoRecord = mih_next == 1;
    return TRUE;
}

static LONG rec_calls;
static CHAR rec_char;

static VOID EXPENTRY RecordHook( HAB h, PQMSG pq )
{
    h = h;
    rec_calls++;
    rec_char = (CHAR)SHORT1FROMMP( pq->mp2 );
}

/* The device-context hook. */
static LONG dc_made, dc_freed;
static HDC  dc_hdc;
static HWND dc_hwnd;

static BOOL EXPENTRY WindowDCHook( HAB h, HDC hdc, HWND hwnd, BOOL flAssociate )
{
    h = h;
    if( flAssociate ) dc_made++; else dc_freed++;
    dc_hdc = hdc;
    dc_hwnd = hwnd;
    return TRUE;
}

int main( void )
{
    ULONG   flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_SIZEBORDER;
    QMSG    qmsg;
    TID     tid;
    HMTX    mtx;
    HEV     sem;
    char    line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "MsgHookTest", ClientWndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "MsgHookTest",
                                "PM Message Hook Test", 0, NULLHANDLE, 0, &client );

    /* ---- the input hook ---- */
    check( "WinSetHook(HK_INPUT)", WinSetHook( hab, HMQ_CURRENT, HK_INPUT, (PFN)InputHook, NULLHANDLE ), TRUE );
    WinPostMsg( client, MSG_PLAIN, MPFROMLONG( 5 ), 0 );
    check( "WinGetMsg with an input hook", WinGetMsg( hab, &qmsg, NULLHANDLE, FIRST_TEST, LAST_TEST ), TRUE );
    check( "-> the message", qmsg.msg, MSG_PLAIN );
    check( "-> the hook was called", input_calls, 1 );
    check( "-> with the message", input_msg, MSG_PLAIN );
    check( "-> and PM_REMOVE", input_fs, PM_REMOVE );

    WinPostMsg( client, MSG_SWALLOWED, 0, 0 );
    WinPostMsg( client, MSG_NEXT, 0, 0 );
    input_calls = 0;
    check( "WinGetMsg after a swallowed message", WinGetMsg( hab, &qmsg, NULLHANDLE, FIRST_TEST, LAST_TEST ), TRUE );
    check( "-> the next message", qmsg.msg, MSG_NEXT );
    check( "-> the hook saw both", input_calls, 2 );

    WinPostMsg( client, MSG_CHANGED, MPFROMLONG( 1 ), 0 );
    WinGetMsg( hab, &qmsg, NULLHANDLE, FIRST_TEST, LAST_TEST );
    check( "a hook changes the message", LONGFROMMP( qmsg.mp1 ), 99 );

    WinPostMsg( client, MSG_PLAIN, 0, 0 );
    check( "WinPeekMsg(PM_NOREMOVE)", WinPeekMsg( hab, &qmsg, client, MSG_PLAIN, MSG_PLAIN, PM_NOREMOVE ), TRUE );
    check( "-> the hook got PM_NOREMOVE", input_fs, PM_NOREMOVE );
    check( "WinPeekMsg(PM_REMOVE)", WinPeekMsg( hab, &qmsg, client, MSG_PLAIN, MSG_PLAIN, PM_REMOVE ), TRUE );
    check( "-> the hook got PM_REMOVE", input_fs, PM_REMOVE );

    check( "WinReleaseHook(HK_INPUT)", WinReleaseHook( hab, HMQ_CURRENT, HK_INPUT, (PFN)InputHook, NULLHANDLE ), TRUE );
    check( "WinReleaseHook(HK_INPUT) again", WinReleaseHook( hab, HMQ_CURRENT, HK_INPUT, (PFN)InputHook, NULLHANDLE ), FALSE );
    input_calls = 0;
    WinPostMsg( client, MSG_PLAIN, 0, 0 );
    WinGetMsg( hab, &qmsg, NULLHANDLE, FIRST_TEST, LAST_TEST );
    check( "a released hook is not called", input_calls, 0 );

    /* ---- the check-message-filter hook ---- */
    check( "WinSetHook(HK_CHECKMSGFILTER)", WinSetHook( hab, HMQ_CURRENT, HK_CHECKMSGFILTER, (PFN)CheckFilterHook, NULLHANDLE ), TRUE );
    WinPostMsg( client, MSG_PLAIN, 0, 0 );
    check( "WinPeekMsg, a message it leaves to the range", WinPeekMsg( hab, &qmsg, client, MSG_FILTER, MSG_FILTER, PM_NOREMOVE ), FALSE );
    check( "-> the hook was asked once", cmf_calls, 1 );
    check( "-> about the message", cmf_msg, MSG_PLAIN );
    check( "-> with msgFirst", cmf_first, MSG_FILTER );
    check( "-> with msgLast", cmf_last, MSG_FILTER );
    check( "-> with PM_NOREMOVE", cmf_fl, PM_NOREMOVE );
    WinPostMsg( client, MSG_NEXT, 0, 0 );
    check( "WinWaitMsg, a message it takes", WinWaitMsg( hab, MSG_FILTER, MSG_FILTER ), TRUE );
    check( "WinGetMsg, a message it takes", WinGetMsg( hab, &qmsg, client, MSG_FILTER, MSG_FILTER ), TRUE );
    check( "-> out of the range", qmsg.msg, MSG_NEXT );
    check( "-> with PM_REMOVE", cmf_fl, PM_REMOVE );
    cmf_calls = 0;
    check( "WinPeekMsg without a range", WinPeekMsg( hab, &qmsg, client, 0, 0, PM_REMOVE ), TRUE );
    check( "-> the message left in the queue", qmsg.msg, MSG_PLAIN );
    check( "-> the hook was not asked", cmf_calls, 0 );
    WinReleaseHook( hab, HMQ_CURRENT, HK_CHECKMSGFILTER, (PFN)CheckFilterHook, NULLHANDLE );

    /* ---- the send hook ---- */
    check( "WinSetHook(HK_SENDMSG)", WinSetHook( hab, HMQ_CURRENT, HK_SENDMSG, (PFN)SendHook, NULLHANDLE ), TRUE );
    check( "WinSendMsg with a send hook", LONGFROMMR( WinSendMsg( client, MSG_SENT, MPFROMLONG( 3 ), MPFROMLONG( 4 ) ) ), 7 );
    check( "-> the hook was called", send_calls, 1 );
    check( "-> SMHSTRUCT.msg", send_smh.msg, MSG_SENT );
    check( "-> SMHSTRUCT.hwnd", send_smh.hwnd, client );
    check( "-> SMHSTRUCT.mp1", LONGFROMMP( send_smh.mp1 ), 3 );
    check( "-> SMHSTRUCT.mp2", LONGFROMMP( send_smh.mp2 ), 4 );
    check( "-> SMHSTRUCT.model", send_smh.model, PM_MODEL_2X );
    check( "-> not inter-task", send_inter, FALSE );

    /* ---- WinInSendMsg ---- */
    WinSendMsg( client, MSG_SAME, 0, 0 );
    check( "WinInSendMsg in a message this thread sent", in_send_same, FALSE );
    DosCreateEventSem( NULL, &thr_done, 0, FALSE );
    DosCreateThread( &tid, second_thread, 0, 0, 0x8000 );
    check( "WinWaitEventSem(second thread done)", WinWaitEventSem( thr_done, 5000 ), NO_ERROR );
    check( "WinInSendMsg in a message another thread sent", in_send_other, TRUE );
    check( "-> its WinSendMsg result", thr_result, 7 );
    check( "-> the send hook saw an inter-task send", send_inter, TRUE );
    check( "-> of that message", send_smh.msg, MSG_OTHER );
    check( "WinReleaseHook(HK_SENDMSG)", WinReleaseHook( hab, HMQ_CURRENT, HK_SENDMSG, (PFN)SendHook, NULLHANDLE ), TRUE );
    send_calls = 0;
    WinSendMsg( client, MSG_SENT, 0, 0 );
    check( "-> not called any more", send_calls, 0 );

    /* ---- WinPostQueueMsg ---- */
    check( "WinPostQueueMsg", WinPostQueueMsg( hmq, MSG_QUEUE, MPFROMLONG( 6 ), 0 ), TRUE );
    WinGetMsg( hab, &qmsg, NULLHANDLE, FIRST_TEST, LAST_TEST );
    check( "-> the message", qmsg.msg, MSG_QUEUE );
    check( "-> for no window", qmsg.hwnd, NULLHANDLE );
    check( "-> mp1", LONGFROMMP( qmsg.mp1 ), 6 );
    check( "WinPostQueueMsg(bad hmq)", WinPostQueueMsg( (HMQ)0xDEAD, MSG_QUEUE, 0, 0 ), FALSE );

    /* ---- WinBroadcastMsg ---- */
    check( "WinBroadcastMsg(BMSG_SEND | BMSG_DESCENDANTS)",
           WinBroadcastMsg( frame, MSG_BCAST, 0, 0, BMSG_SEND | BMSG_DESCENDANTS ), TRUE );
    check( "-> the client got it once", bcast_calls, 1 );
    check( "-> as itself", bcast_hwnd, client );
    check( "WinBroadcastMsg(BMSG_POST)", WinBroadcastMsg( frame, MSG_BPOST, 0, 0, BMSG_POST ), TRUE );
    check( "-> posted to the client", WinPeekMsg( hab, &qmsg, client, MSG_BPOST, MSG_BPOST, PM_REMOVE ), TRUE );
    check( "WinBroadcastMsg(BMSG_POSTQUEUE)", WinBroadcastMsg( HWND_DESKTOP, MSG_BQUEUE, 0, 0, BMSG_POSTQUEUE ), TRUE );
    check( "-> posted to the queue", WinPeekMsg( hab, &qmsg, NULLHANDLE, MSG_BQUEUE, MSG_BQUEUE, PM_REMOVE ), TRUE );
    check( "-> for no window", qmsg.hwnd, NULLHANDLE );

    /* ---- WinWaitMsg ---- */
    WinPostQueueMsg( hmq, MSG_WAIT, 0, 0 );
    check( "WinWaitMsg", WinWaitMsg( hab, MSG_WAIT, MSG_WAIT ), TRUE );
    check( "-> leaves the message", WinPeekMsg( hab, &qmsg, NULLHANDLE, MSG_WAIT, MSG_WAIT, PM_REMOVE ), TRUE );

    /* ---- semaphores ---- */
    DosCreateEventSem( NULL, &sem, 0, FALSE );
    check( "WinWaitEventSem(reset, 10 ms)", WinWaitEventSem( sem, 10 ), ERROR_TIMEOUT );
    DosPostEventSem( sem );
    check( "WinWaitEventSem(posted)", WinWaitEventSem( sem, 10 ), NO_ERROR );
    DosCreateMutexSem( NULL, &mtx, 0, FALSE );
    check( "WinRequestMutexSem", WinRequestMutexSem( mtx, SEM_INDEFINITE_WAIT ), NO_ERROR );
    DosReleaseMutexSem( mtx );

    /* ---- the message-filter hook ---- */
    qmsg.hwnd = client;
    qmsg.msg  = MSG_FILTER;
    check( "WinCallMsgFilter without hooks", WinCallMsgFilter( hab, &qmsg, MSGF_TEST ), FALSE );
    check( "WinSetHook(HK_MSGFILTER)", WinSetHook( hab, HMQ_CURRENT, HK_MSGFILTER, (PFN)FilterHook, NULLHANDLE ), TRUE );
    check( "WinCallMsgFilter, the hook handles it", WinCallMsgFilter( hab, &qmsg, MSGF_TEST ), TRUE );
    check( "-> the hook got the message", filter_msg, MSG_FILTER );
    check( "-> and the filter code", filter_msgf, MSGF_TEST );
    check( "WinCallMsgFilter, the hook leaves it", WinCallMsgFilter( hab, &qmsg, MSGF_TEST + 1 ), FALSE );
    check( "-> called twice", filter_calls, 2 );
    WinReleaseHook( hab, HMQ_CURRENT, HK_MSGFILTER, (PFN)FilterHook, NULLHANDLE );

    /* ---- the help hook ---- */
    check( "WinSetHook(HK_HELP)", WinSetHook( hab, HMQ_CURRENT, HK_HELP, (PFN)HelpHook, NULLHANDLE ), TRUE );
    WinSendMsg( client, WM_HELP, MPFROMSHORT( 5 ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
    check( "WM_HELP calls the help hook", help_calls, 1 );
    check( "-> in a frame", help_mode, HLPM_FRAME );
    check( "-> with a position", help_rect_given, TRUE );
    check( "-> that has a width", help_rect.xRight > help_rect.xLeft, TRUE );
    WinSendMsg( client, WM_HELP, MPFROMSHORT( 0x123 ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    check( "WM_HELP from a menu", help_mode, HLPM_MENU );
    check( "-> the item", help_subtopic, 0x123 );
    WinReleaseHook( hab, HMQ_CURRENT, HK_HELP, (PFN)HelpHook, NULLHANDLE );

    /* ---- the destroy-window hook ---- */
    {
        HWND child = WinCreateWindow( client, "MsgHookTest", "", 0, 0, 0, 10, 10, client, HWND_TOP, 7, NULL, NULL );
        check( "WinSetHook(HK_DESTROYWINDOW)", WinSetHook( hab, HMQ_CURRENT, HK_DESTROYWINDOW, (PFN)DestroyHook, NULLHANDLE ), TRUE );
        destroy_msgs = 0;
        check( "WinDestroyWindow with a destroy-window hook", WinDestroyWindow( child ), TRUE );
        check( "-> the hook was called once", destroy_calls, 1 );
        check( "-> for the window", destroy_hwnd, child );
        check( "-> after its WM_DESTROY", destroy_msgs, 1 );
        check( "-> while it still exists", destroy_alive, TRUE );
        check( "-> gone afterwards", WinIsWindow( hab, child ), FALSE );
        WinReleaseHook( hab, HMQ_CURRENT, HK_DESTROYWINDOW, (PFN)DestroyHook, NULLHANDLE );
    }

    /* ---- the code-page changed hook ---- */
    {
        ULONG before = WinQueryCp( hmq );
        check( "WinSetHook(HK_CODEPAGECHANGED)", WinSetHook( hab, HMQ_CURRENT, HK_CODEPAGECHANGED, (PFN)CodePageHook, NULLHANDLE ), TRUE );
        check( "WinSetCp(850)", WinSetCp( hmq, 850 ), TRUE );
        check( "-> the hook was called", cp_calls, 1 );
        check( "-> for the queue", cp_hmq, hmq );
        check( "-> with the old code page", cp_old, before );
        check( "-> and the new one", cp_new, 850 );
        check( "-> set before the hook", cp_queried, 850 );
        WinReleaseHook( hab, HMQ_CURRENT, HK_CODEPAGECHANGED, (PFN)CodePageHook, NULLHANDLE );
        WinSetCp( hmq, before );
        check( "-> not called once released", cp_calls, 1 );
    }

    /* ---- the message-input hook ---- */
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
    WinSetFocus( HWND_DESKTOP, client );
    WinSetHook( hab, HMQ_CURRENT, HK_JOURNALRECORD, (PFN)RecordHook, NULLHANDLE );
    check( "WinSetHook(HK_MSGINPUT)", WinSetHook( hab, HMQ_CURRENT, HK_MSGINPUT, (PFN)MsgInputHook, NULLHANDLE ), TRUE );
    check( "WinGetMsg gets its key", WinGetMsg( hab, &qmsg, NULLHANDLE, WM_CHAR, WM_CHAR ), TRUE );
    check( "-> the first", SHORT1FROMMP( qmsg.mp2 ), 'a' );
    check( "-> for the focus window", qmsg.hwnd, client );
    check( "-> recorded", rec_calls == 1 && rec_char == 'a', TRUE );
    check( "-> not told to advance yet", mih_skips, 0 );
    check( "WinPeekMsg gets the next", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_CHAR, WM_CHAR, PM_REMOVE ), TRUE );
    check( "-> the second", SHORT1FROMMP( qmsg.mp2 ), 'b' );
    check( "-> the hook advanced once", mih_skips, 1 );
    check( "-> not recorded, as it asked", rec_calls, 1 );
    check( "WinPeekMsg when it has no more", WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_CHAR, WM_CHAR, PM_REMOVE ), FALSE );
    WinReleaseHook( hab, HMQ_CURRENT, HK_MSGINPUT, (PFN)MsgInputHook, NULLHANDLE );
    WinReleaseHook( hab, HMQ_CURRENT, HK_JOURNALRECORD, (PFN)RecordHook, NULLHANDLE );

    /* ---- the device-context hook ---- */
    {
        HWND child = WinCreateWindow( client, WC_STATIC, "", 0, 0, 0, 10, 10, client, HWND_TOP, 78, NULL, NULL );
        HDC hdc;
        check( "WinSetHook(HK_WINDOWDC)", WinSetHook( hab, HMQ_CURRENT, HK_WINDOWDC, (PFN)WindowDCHook, NULLHANDLE ), TRUE );
        hdc = WinOpenWindowDC( child );
        check( "WinOpenWindowDC calls the hook", dc_made, 1 );
        check( "-> with the device context", dc_hdc, hdc );
        check( "-> and the window", dc_hwnd, child );
        check( "-> once a window", WinOpenWindowDC( child ) == hdc && dc_made == 1, TRUE );
        dc_hdc = NULLHANDLE;
        WinDestroyWindow( child );
        check( "WinDestroyWindow frees it", dc_freed, 1 );
        check( "-> the hook told which", dc_hdc == hdc && dc_hwnd == child, TRUE );
        WinReleaseHook( hab, HMQ_CURRENT, HK_WINDOWDC, (PFN)WindowDCHook, NULLHANDLE );
    }

    /* ---- the find-word hook ---- */
    {
        static CHAR text[] = "aaaa bbbb cccc";
        HPS   hps = WinGetPS( client );
        RECTL rc;
        rc.xLeft = 0; rc.yBottom = 0; rc.xRight = 0; rc.yTop = 40;
        check( "WinDrawText(DT_WORDBREAK), one pel wide", WinDrawText( hps, 14, text, &rc, 0, 0, DT_WORDBREAK ), 4 );
        check( "WinSetHook(HK_FINDWORD)", WinSetHook( hab, HMQ_CURRENT, HK_FINDWORD, (PFN)FindWordHook, NULLHANDLE ), TRUE );
        check( "-> WinDrawText breaks where the hook says", WinDrawText( hps, 14, text, &rc, 0, 0, DT_WORDBREAK ), 2 );
        check( "-> the hook was called once", word_calls, 1 );
        check( "-> with the length", word_cb, 14 );
        check( "-> and the character at the right edge", word_ich, 4 );
        check( "-> NUL-terminated: cb 0", WinDrawText( hps, -1, text, &rc, 0, 0, DT_WORDBREAK ) == 2 && word_cb == 0, TRUE );
        word_break = FALSE;
        check( "-> FALSE: the default break", WinDrawText( hps, 14, text, &rc, 0, 0, DT_WORDBREAK ), 4 );
        word_calls = 0;
        rc.xRight = 999;
        WinDrawText( hps, 14, text, &rc, 0, 0, DT_WORDBREAK );
        check( "-> not called when the line fits", word_calls, 0 );
        WinReleaseHook( hab, HMQ_CURRENT, HK_FINDWORD, (PFN)FindWordHook, NULLHANDLE );
        WinReleasePS( hps );
    }

    /* ---- a broadcast to frames only ---- */
    bcast_calls = 0;
    check( "WinBroadcastMsg(BMSG_SEND | BMSG_FRAMEONLY)",
           WinBroadcastMsg( HWND_DESKTOP, MSG_BCAST, 0, 0, BMSG_SEND | BMSG_FRAMEONLY ), TRUE );
    check( "-> the frame hands it on to its client, once", bcast_calls == 1 && bcast_hwnd == client, TRUE );

    /* ---- bad arguments ---- */
    check( "WinSetHook(bad hmq)", WinSetHook( hab, (HMQ)0xDEAD, HK_INPUT, (PFN)InputHook, NULLHANDLE ), FALSE );
    check( "WinSetHook(unknown hook type)", WinSetHook( hab, HMQ_CURRENT, 14, (PFN)InputHook, NULLHANDLE ), FALSE );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );

    p = append_str( line, "pm_msg_hook_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinTerminate( hab );
    return 0;
}
