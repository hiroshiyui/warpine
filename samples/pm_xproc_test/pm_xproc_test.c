/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_xproc_test.c - calls on another program's windows, under Warpine
 *
 * Warpine runs every OS/2 process as a host process of its own; on the
 * session's desktop server (ADR-0052) their window handles are unique in
 * the session, and calls on another program's window go through the
 * server to the program the window belongs to (phase B).
 *
 * The program starts itself again as a child (the argument "child" in
 * pib_pchcmd, never in argv). The child shows frame B, titled "Program B",
 * with a client of class "XProcTest" whose QWL_USER word holds 'WARK', and
 * publishes its handles and process id in named shared memory. The parent
 * (frame A) takes activation back from B (WinSetActiveWindow on its own
 * frame: B is told it lost activation), then calls on B:
 *
 *   - WinIsWindow, WinQueryWindowProcess, WinQueryWindowText,
 *     WinQueryWindowTextLength, WinQueryWindowPos, WinQueryWindowRect,
 *     WinIsWindowVisible, WinIsWindowEnabled, WinQueryClassName,
 *     WinQueryWindowULong, WinQueryWindowUShort, WinQueryWindow;
 *   - WinSendMsg: B's thread runs its window procedure (WinInSendMsg is
 *     TRUE there) after B's send hook (fInterTask TRUE), and A gets its
 *     result; a message B's procedure sends back to A meanwhile runs in A
 *     while A waits;
 *   - WinBeginEnumWindows / WinGetNextWindow / WinEndEnumWindows on the
 *     desktop (A's frame above B's) and on B's frame (its client);
 *   - WinBroadcastMsg(HWND_DESKTOP) posted and sent: both programs'
 *     clients get it;
 *   - WinSetWindowText, read back with WinQueryWindowText;
 *   - WinDestroyWindow fails, as for another thread's window;
 *   - WinQuerySysModalWindow, which names B's frame while B made it so;
 *   - WinPostMsg, which B receives with its parameters, and WinPostQueueMsg
 *     to the queue QWL_HMQ of its window names, which this program's own
 *     queue does not get;
 *   - WinSetWindowPos (move and size: B's client gets WM_SIZE), then
 *     WinSetActiveWindow: B becomes the active window, A loses activation,
 *     and WinQueryActiveWindow in A names B;
 *   - WinSetWindowPos(SWP_MAXIMIZE), which B's client refuses through
 *     WM_MINMAXFRAME, then WinSetWindowPos(SWP_MINIMIZE), which it allows,
 *     and WinShowWindow(FALSE);
 *
 * and once the child has ended, B's handle is no window any more and
 * WinSendMsg to it fails. Each
 * check is written to stdout:
 *
 *   pm_xproc_test: <name>: ok
 *   pm_xproc_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_xproc_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINHOOKS
#define INCL_WINSTDCNR
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define SHARED_NAME "\\SHAREMEM\\WARPINE_XPROC"
#define ID_POLL     1
#define POLL_MS     100
#define WAIT_POLLS  50            /* 5 s for anything asynchronous */
#define WM_XPROC    ( WM_USER + 1 )
#define WM_XSEND    ( WM_USER + 2 )   /* to B: returns mp1 * mp2 + 1000 */
#define WM_XBACK    ( WM_USER + 3 )   /* to B: sends WM_XECHO(mp1) to A, + 1 */
#define WM_XECHO    ( WM_USER + 4 )   /* to A: returns mp1 * 2 */
#define WM_XBPOST   ( WM_USER + 5 )   /* broadcast, posted */
#define WM_XBSEND   ( WM_USER + 6 )   /* broadcast, sent */
#define WM_XQUEUE   ( WM_USER + 7 )   /* to B's queue, for no window */
#define WM_XMODAL   ( WM_USER + 8 )   /* to B: its frame system-modal, or not */
#define LIST_ITEM   "In program B"
#define USER_WORD   0x5741524BUL  /* 'WARK' */

#define LEFT_X      40
#define RIGHT_X     400
#define FRAME_Y     400
#define FRAME_CX    300
#define FRAME_CY    200
#define MOVED_X     420
#define MOVED_Y     300
#define MOVED_CX    280
#define MOVED_CY    150

typedef struct {
    ULONG child_frame;
    ULONG child_client;
    ULONG child_pid;
    LONG  child_ready;
    LONG  stop;
    LONG  child_done;
    ULONG posted_mp1;           /* WM_XPROC as B received it */
    ULONG posted_mp2;
    LONG  b_sized_cx;           /* WM_SIZE: B's client's new width */
    LONG  b_activated;          /* WM_ACTIVATE TRUE reached B */
    LONG  b_deactivated;        /* WM_ACTIVATE FALSE reached B */
    ULONG parent_client;
    LONG  b_in_send;            /* WinInSendMsg in B's WM_XSEND */
    ULONG b_send_tid;           /* the thread that ran it */
    LONG  b_hook_inter;         /* B's send hook saw WM_XSEND: fInterTask + 1 */
    LONG  b_bcast_post;         /* WM_XBPOST's mp1 at B */
    LONG  b_bcast_send;         /* WM_XBSEND's mp1 at B */
    LONG  veto_maximize;        /* B's client refuses SWP_MAXIMIZE */
    LONG  b_minmax;             /* WM_MINMAXFRAME calls at B */
    LONG  b_queue;              /* WM_XQUEUE's mp1 in B's queue */
    ULONG child_list;           /* B's list box, one item */
    char  text[32];             /* a buffer both programs have */
} SHARED;

static HAB     hab;
static HWND    frame, client;
static SHARED *sh;
static int     is_child;
static int     step = 0;
static int     waited = 0;
static int     a_deactivated = 0;
static int     a_in_send = -1;          /* WinInSendMsg in A's WM_XECHO */
static LONG    a_bcast_post = 0, a_bcast_send = 0, a_queue = 0;
static int     n_checks = 0, n_passed = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void report( const char *what, BOOL ok, const char *got, const char *want )
{
    char line[200];
    if( ok ) {
        sprintf( line, "pm_xproc_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_xproc_test: %s: FAIL got %s want %s\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static void check( const char *what, LONG got, LONG want )
{
    char g[16], w[16];
    sprintf( g, "%ld", got );
    sprintf( w, "%ld", want );
    report( what, got == want, g, w );
}

static void check_str( const char *what, const char *got, const char *want )
{
    report( what, strcmp( got, want ) == 0, got[0] ? got : "(nothing)", want );
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *arguments( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static ULONG own_pid( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    return ppib->pib_ulpid;
}

static APIRET start_child( void )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    int         n;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return 1;
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    n = strlen( me ) + 1;
    strcpy( args + n, "child" );
    return DosExecPgm( NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me );
}

/* The calls answered at once by the child's window manager. */
static void query_checks( void )
{
    HWND  b = sh->child_frame, bc = sh->child_client;
    PID   pid = 0;
    TID   tid = 0;
    SWP   swp;
    RECTL rcl;
    char  buf[64];
    LONG  n;

    check( "WinIsWindow on the other program's frame", WinIsWindow( hab, b ), TRUE );
    check( "WinIsWindow on an unused handle of its slot", WinIsWindow( hab, ( b & 0xFFF00000UL ) | 0xFFFFF ), FALSE );
    check( "WinQueryWindowProcess", WinQueryWindowProcess( b, &pid, &tid ), TRUE );
    check( "  its process is the child", pid, sh->child_pid );
    check( "  which is not this process", pid != own_pid(), TRUE );
    check( "  its thread is thread 1", tid, 1 );
    memset( buf, 0, sizeof( buf ) );
    n = WinQueryWindowText( b, sizeof( buf ), buf );
    check_str( "WinQueryWindowText", buf, "Program B" );
    check( "  its length", n, 9 );
    check( "WinQueryWindowTextLength", WinQueryWindowTextLength( b ), 9 );
    memset( &swp, 0, sizeof( swp ) );
    check( "WinQueryWindowPos", WinQueryWindowPos( b, &swp ), TRUE );
    check( "  x", swp.x, RIGHT_X );
    check( "  y", swp.y, FRAME_Y );
    check( "  cx", swp.cx, FRAME_CX );
    check( "  cy", swp.cy, FRAME_CY );
    check( "  hwnd", swp.hwnd, b );
    memset( &rcl, 0xFF, sizeof( rcl ) );
    check( "WinQueryWindowRect of its client", WinQueryWindowRect( bc, &rcl ), TRUE );
    check( "  a rectangle at the origin", rcl.xLeft == 0 && rcl.yBottom == 0 && rcl.xRight > 0 && rcl.yTop > 0, TRUE );
    check( "WinIsWindowVisible", WinIsWindowVisible( b ), TRUE );
    check( "WinIsWindowEnabled", WinIsWindowEnabled( b ), TRUE );
    memset( buf, 0, sizeof( buf ) );
    WinQueryClassName( bc, sizeof( buf ), buf );
    check_str( "WinQueryClassName of its client", buf, "XProcTest" );
    check( "WinQueryWindowULong(QWL_USER)", WinQueryWindowULong( bc, QWL_USER ) == USER_WORD, TRUE );
    check( "WinQueryWindowUShort(QWS_ID)", WinQueryWindowUShort( bc, QWS_ID ), FID_CLIENT );
    check( "WinQueryWindow(QW_PARENT) of its client", WinQueryWindow( bc, QW_PARENT ) == b, TRUE );
}

static ULONG own_tid( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    return ptib->tib_ptib2->tib2_ultid;
}

static VOID EXPENTRY SendHook( HAB h, PSMHSTRUCT psmh, BOOL fInterTask )
{
    (void)h;
    if( psmh->msg == WM_XSEND ) sh->b_hook_inter = fInterTask ? 2 : 1;
}

/* The windows below `parent`, in the order enumerated: up to `max`. */
static int enum_windows( HWND parent, HWND *out, int max )
{
    HENUM henum = WinBeginEnumWindows( parent );
    HWND  h;
    int   n = 0;
    if( henum == NULLHANDLE ) return -1;
    while( ( h = WinGetNextWindow( henum ) ) != NULLHANDLE ) {
        if( n < max ) out[n] = h;
        n++;
    }
    if( !WinEndEnumWindows( henum ) ) return -2;
    return n;
}

static int index_of( HWND *list, int n, HWND h )
{
    int i;
    for( i = 0; i < n && i < 64; i++ ) if( list[i] == h ) return i;
    return -1;
}

/* Window lists that include the other program's windows. */
static void enum_checks( void )
{
    HWND list[64];
    int  n, ia, ib;

    n = enum_windows( HWND_DESKTOP, list, 64 );
    ia = index_of( list, n, frame );
    ib = index_of( list, n, sh->child_frame );
    check( "WinBeginEnumWindows(HWND_DESKTOP) lists this program's frame", ia >= 0, TRUE );
    check( "  and the other program's", ib >= 0, TRUE );
    check( "  the active one first", ia < ib, TRUE );
    n = enum_windows( sh->child_frame, list, 64 );
    check( "WinBeginEnumWindows on the other program's frame lists its client",
           index_of( list, n, sh->child_client ) >= 0, TRUE );
    check( "WinGetNextWindow on an ended enumeration fails", WinGetNextWindow( (HENUM)1 ), NULLHANDLE );
}

/* Messages sent to the child's window, run by its thread. */
static void send_checks( void )
{
    HWND  b = sh->child_frame, bc = sh->child_client;
    char  buf[64];

    check( "WinSendMsg returns the other program's result",
           LONGFROMMR( WinSendMsg( bc, WM_XSEND, MPFROMLONG( 6 ), MPFROMLONG( 7 ) ) ), 1042 );
    check( "  WinInSendMsg was TRUE in its window procedure", sh->b_in_send, TRUE );
    check( "  which ran on the window's thread", sh->b_send_tid, 1 );
    check( "  after its queue's send hook, told it came from another task", sh->b_hook_inter, 2 );
    check( "WinSendMsg while the other program sends back",
           LONGFROMMR( WinSendMsg( bc, WM_XBACK, MPFROMLONG( 21 ), 0 ) ), 43 );
    check( "  this program ran the message sent back while it waited", a_in_send, TRUE );
    check( "WinInSendMsg here is FALSE again", WinInSendMsg( hab ), FALSE );
    check( "WinSetWindowText", WinSetWindowText( b, "Program B2" ), TRUE );
    memset( buf, 0, sizeof( buf ) );
    WinQueryWindowText( b, sizeof( buf ), buf );
    check_str( "  the other program's title changed", buf, "Program B2" );
    check( "WinDestroyWindow of another program's window fails", WinDestroyWindow( b ), FALSE );
    check( "  it is still a window", WinIsWindow( hab, b ), TRUE );
}

static SHORT EXPENTRY never_called( PVOID a, PVOID b, PVOID c )
{
    (void)a; (void)b; (void)c;
    return 0;
}

/* Messages with pointers to a control of the child's: its memory is not
 * this program's, so only what lies in shared memory is followed. */
static void pointer_checks( void )
{
    HWND  list = sh->child_list;
    static char mine[32];
    ULONG i, touched = 0;

    memset( mine, 'a', sizeof( mine ) - 1 );
    check( "LM_QUERYITEMTEXT into shared memory",
           LONGFROMMR( WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( sh->text ) ), MPFROMP( sh->text ) ) ),
           (LONG)strlen( LIST_ITEM ) );
    check_str( "  the other program's item", sh->text, LIST_ITEM );
    check( "LM_QUERYITEMTEXT into this program's own memory",
           LONGFROMMR( WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( mine ) ), MPFROMP( mine ) ) ), 0 );
    for( i = 0; i < sizeof( mine ) - 1; i++ ) if( mine[i] != 'a' ) touched++;
    check( "  nothing written here", touched, 0 );
    WinSendMsg( list, LM_SETITEMTEXT, MPFROMSHORT( 0 ), MPFROMP( mine ) );
    WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( sh->text ) ), MPFROMP( sh->text ) );
    check_str( "LM_SETITEMTEXT from it changes nothing", sh->text, LIST_ITEM );
    check( "CM_SORTRECORD with this program's procedure",
           LONGFROMMR( WinSendMsg( list, CM_SORTRECORD, MPFROMP( never_called ), 0 ) ), 0 );
}

/* The calls that change the child's windows. */
/* The desktop server tells of the system-modal window: it is waited for. */
static BOOL modal_becomes( HWND hwnd )
{
    int i;

    for( i = 0; i < 100 && WinQuerySysModalWindow( HWND_DESKTOP ) != hwnd; i++ ) DosSleep( 50 );
    return i < 100;
}

static void modal_checks( void )
{
    check( "B's frame becomes system-modal", SHORT1FROMMR( WinSendMsg( sh->child_client, WM_XMODAL, MPFROMLONG( 1 ), 0 ) ), TRUE );
    check( "  WinQuerySysModalWindow names it", modal_becomes( (HWND)sh->child_frame ), TRUE );
    check( "  it is not this program's to set", WinSetSysModalWindow( HWND_DESKTOP, (HWND)sh->child_frame ), FALSE );
    WinSendMsg( sh->child_client, WM_XMODAL, 0, 0 );
    check( "  and its end", modal_becomes( NULLHANDLE ), TRUE );
}

static void change_calls( void )
{
    HWND b = sh->child_frame;
    SWP  swp;

    modal_checks();
    check( "WinPostMsg", WinPostMsg( sh->child_client, WM_XPROC, MPFROMLONG( 42 ), MPFROMLONG( 4242 ) ), TRUE );
    check( "WinPostQueueMsg to the other program's queue",
           WinPostQueueMsg( (HMQ)WinQueryWindowULong( sh->child_client, QWL_HMQ ), WM_XQUEUE, MPFROMLONG( 99 ), 0 ), TRUE );
    check( "WinBroadcastMsg(HWND_DESKTOP, BMSG_POST)",
           WinBroadcastMsg( HWND_DESKTOP, WM_XBPOST, MPFROMLONG( 77 ), 0, BMSG_POST | BMSG_DESCENDANTS ), TRUE );
    check( "WinBroadcastMsg(HWND_DESKTOP, BMSG_SEND)",
           WinBroadcastMsg( HWND_DESKTOP, WM_XBSEND, MPFROMLONG( 88 ), 0, BMSG_SEND | BMSG_DESCENDANTS ), TRUE );
    check( "  this program's client got the sent one at once", a_bcast_send, 88 );
    check( "WinSetWindowPos (move and size)",
           WinSetWindowPos( b, HWND_TOP, MOVED_X, MOVED_Y, MOVED_CX, MOVED_CY, SWP_MOVE | SWP_SIZE ), TRUE );
    memset( &swp, 0, sizeof( swp ) );
    WinQueryWindowPos( b, &swp );
    check( "  it moved", swp.x == MOVED_X && swp.y == MOVED_Y, TRUE );
    check( "  it was sized", swp.cx == MOVED_CX && swp.cy == MOVED_CY, TRUE );
    check( "WinSetActiveWindow", WinSetActiveWindow( HWND_DESKTOP, b ), TRUE );
}

/* What reaches the child, and the activation, once it arrived. */
static BOOL arrived( void )
{
    return sh->posted_mp1 == 42 && sh->b_queue != 0 && sh->b_sized_cx != 0 && sh->b_activated && a_deactivated
        && sh->b_bcast_post == 77 && sh->b_bcast_send == 88 && a_bcast_post == 77
        && WinQueryActiveWindow( HWND_DESKTOP ) == sh->child_frame;
}

static void arrival_checks( void )
{
    check( "the posted message reached the other program", sh->posted_mp1, 42 );
    check( "  with its second parameter", sh->posted_mp2, 4242 );
    check( "the message for its queue too", sh->b_queue, 99 );
    check( "  and not this program's", a_queue, 0 );
    check( "the posted broadcast reached the other program", sh->b_bcast_post, 77 );
    check( "  and this one", a_bcast_post, 77 );
    check( "the sent broadcast reached the other program", sh->b_bcast_send, 88 );
    check( "its client was told its new size", sh->b_sized_cx > 0 && sh->b_sized_cx <= MOVED_CX, TRUE );
    check( "it became the active window", sh->b_activated, 1 );
    check( "this program's frame lost activation", a_deactivated, 1 );
    check( "WinQueryActiveWindow names the other program's frame",
           WinQueryActiveWindow( HWND_DESKTOP ) == sh->child_frame, TRUE );
}

static void hide_calls( void )
{
    HWND b = sh->child_frame;
    SWP  swp;

    sh->veto_maximize = 1;
    check( "WinSetWindowPos(SWP_MAXIMIZE)", WinSetWindowPos( b, 0, 0, 0, 0, 0, SWP_MAXIMIZE ), TRUE );
    check( "  its client was asked (WM_MINMAXFRAME)", sh->b_minmax, 1 );
    memset( &swp, 0, sizeof( swp ) );
    WinQueryWindowPos( b, &swp );
    check( "  it refused: not maximized", ( swp.fl & SWP_MAXIMIZE ) != 0, FALSE );
    sh->veto_maximize = 0;
    check( "WinSetWindowPos(SWP_MINIMIZE)", WinSetWindowPos( b, 0, 0, 0, 0, 0, SWP_MINIMIZE ), TRUE );
    check( "  its client was asked again", sh->b_minmax, 2 );
    memset( &swp, 0, sizeof( swp ) );
    WinQueryWindowPos( b, &swp );
    check( "  it is minimized", ( swp.fl & SWP_MINIMIZE ) != 0, TRUE );
    check( "WinShowWindow(FALSE)", WinShowWindow( b, FALSE ), TRUE );
    check( "  it is hidden", WinIsWindowVisible( b ), FALSE );
}

static void finish( void )
{
    WinStopTimer( hab, client, ID_POLL );
    WinPostMsg( client, WM_QUIT, 0, 0 );
}

/* The parent's steps, one poll at a time. */
static void parent_poll( void )
{
    waited++;
    switch( step ) {
    case 0:                                     /* the child shows B */
        if( !sh->child_ready ) {
            if( waited > WAIT_POLLS ) {
                check( "the child ran", sh->child_ready, 1 );
                finish();
            }
            return;
        }
        /* A takes activation back from B, which appeared active. */
        sh->b_deactivated = 0;
        WinSetActiveWindow( HWND_DESKTOP, frame );
        step = 1;
        waited = 0;
        return;
    case 1:                                     /* B gave activation up */
        if( !sh->b_deactivated && waited <= WAIT_POLLS ) return;
        check( "the other program's frame lost activation to this one", sh->b_deactivated, 1 );
        query_checks();
        enum_checks();
        send_checks();
        pointer_checks();
        a_deactivated = 0;
        sh->b_activated = 0;
        change_calls();
        step = 2;
        waited = 0;
        return;
    case 2:                                     /* the changes reach B */
        if( !arrived() && waited <= WAIT_POLLS ) return;
        arrival_checks();
        hide_calls();
        sh->stop = 1;
        step = 3;
        waited = 0;
        return;
    case 3:                                     /* the child ends */
        if( WinIsWindow( hab, sh->child_frame ) && waited <= WAIT_POLLS ) return;
        check( "the child ended", sh->child_done, 1 );
        check( "its frame is no window once it ended", WinIsWindow( hab, sh->child_frame ), FALSE );
        check( "WinPostMsg to it fails", WinPostMsg( sh->child_client, WM_XPROC, 0, 0 ), FALSE );
        check( "WinSendMsg to it fails", LONGFROMMR( WinSendMsg( sh->child_client, WM_XSEND, 0, 0 ) ), 0 );
        finish();
        return;
    }
}

MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_XPROC:
        if( is_child ) {
            sh->posted_mp1 = LONGFROMMP( mp1 );
            sh->posted_mp2 = LONGFROMMP( mp2 );
        }
        return 0;

    case WM_XSEND:
        sh->b_in_send = WinInSendMsg( hab );
        sh->b_send_tid = own_tid();
        return MRFROMLONG( LONGFROMMP( mp1 ) * LONGFROMMP( mp2 ) + 1000 );

    case WM_XMODAL:
        return MRFROMSHORT( WinSetSysModalWindow( HWND_DESKTOP, LONGFROMMP( mp1 ) ? (HWND)sh->child_frame : NULLHANDLE ) );

    case WM_XBACK:
        return MRFROMLONG( LONGFROMMR( WinSendMsg( sh->parent_client, WM_XECHO, mp1, 0 ) ) + 1 );

    case WM_XBPOST:
        if( is_child ) sh->b_bcast_post = LONGFROMMP( mp1 ); else a_bcast_post = LONGFROMMP( mp1 );
        return 0;

    case WM_XBSEND:
        if( is_child ) sh->b_bcast_send = LONGFROMMP( mp1 ); else a_bcast_send = LONGFROMMP( mp1 );
        return 0;

    case WM_MINMAXFRAME:
        if( is_child ) {
            PSWP pswp = (PSWP)PVOIDFROMMP( mp1 );
            sh->b_minmax++;
            if( sh->veto_maximize && ( pswp->fl & SWP_MAXIMIZE ) ) return (MRESULT)TRUE;
        }
        break;

    case WM_XECHO:
        a_in_send = WinInSendMsg( hab );
        return MRFROMLONG( LONGFROMMP( mp1 ) * 2 );

    case WM_SIZE:
        /* Only the size the parent set: after its posted message. */
        if( is_child && sh->posted_mp1 == 42 ) sh->b_sized_cx = SHORT1FROMMP( mp2 );
        break;

    case WM_ACTIVATE:
        if( is_child && sh->child_ready ) {
            if( SHORT1FROMMP( mp1 ) ) sh->b_activated = 1; else sh->b_deactivated = 1;
        }
        if( !is_child && !SHORT1FROMMP( mp1 ) ) a_deactivated = 1;
        break;

    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) != ID_POLL ) break;
        if( !is_child ) {
            parent_poll();
        } else if( sh->stop ) {
            sh->child_done = 1;
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;

    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, is_child ? CLR_WHITE : CLR_PALEGRAY );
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
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON;
    char  line[64];
    PVOID mem;

    is_child = strcmp( arguments(), "child" ) == 0;
    if( is_child ) {
        if( DosGetNamedSharedMem( &mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
    } else {
        if( DosAllocSharedMem( &mem, (PSZ)SHARED_NAME, sizeof( SHARED ),
                               PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
        memset( mem, 0, sizeof( SHARED ) );
    }
    sh = (SHARED *)mem;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "XProcTest", ClientWndProc, CS_SIZEREDRAW, sizeof( ULONG ) );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "XProcTest",
                                is_child ? "Program B" : "Program A", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, is_child ? RIGHT_X : LEFT_X, FRAME_Y, FRAME_CX, FRAME_CY,
                     SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_POLL, POLL_MS );
    if( is_child ) {
        WinSetWindowULong( client, QWL_USER, USER_WORD );
        WinSetHook( hab, HMQ_CURRENT, HK_SENDMSG, (PFN)SendHook, NULLHANDLE );
        sh->child_list = WinCreateWindow( client, WC_LISTBOX, "", 0, 0, 0, 100, 60, client, HWND_TOP, 1, NULL, NULL );
        WinSendMsg( sh->child_list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( LIST_ITEM ) );
        sh->child_frame = frame;
        sh->child_client = client;
        sh->child_pid = own_pid();
        sh->child_ready = 1;
    } else {
        sh->parent_client = client;
        if( start_child() != NO_ERROR ) write_stdout( "pm_xproc_test: cannot start the child\r\n" );
    }

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) {
        if( qmsg.msg == WM_XQUEUE && qmsg.hwnd == NULLHANDLE ) {
            if( is_child ) sh->b_queue = LONGFROMMP( qmsg.mp1 );
            else a_queue = LONGFROMMP( qmsg.mp1 );
        }
        WinDispatchMsg( hab, &qmsg );
    }

    if( !is_child ) {
        sprintf( line, "pm_xproc_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
