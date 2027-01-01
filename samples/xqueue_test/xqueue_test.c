/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * xqueue_test.c - a queue between two processes, under Warpine (ADR-0172)
 *
 * The parent creates \QUEUES\XQUEUE_TEST and starts itself again as a
 * child (the argument "child" in pib_pchcmd). The child:
 *   - opens the queue (DosOpenQueue gives the parent's process id);
 *   - cannot create a queue of the same name (ERROR_QUE_DUPLICATE);
 *   - puts "hello" in giveable shared memory, gives it to the parent and
 *     writes an element pointing at it (event 77, priority 0);
 *   - finds one element in it (DosQueryQueue; the parent reads only
 *     after that), and may not read, peek at
 *     or purge it (ERROR_QUE_PROC_NOT_OWNED);
 *   - finds its handle invalid once the parent closed the queue, although
 *     the parent made a new one of the same name (ERROR_QUE_INVALID_HANDLE),
 *     and writes to the new one through a handle of its own;
 *   - closes both, and reports its checks in named shared memory.
 * The parent reads the element: REQUESTDATA names the child and event 77,
 * and the data reads "hello" at the address the child gave. Then it
 * creates named queues until Warpine's bound of 64 named queues a process
 * refuses one with ERROR_QUE_NO_MEMORY (a full session table never pushes
 * out another program's name, code review 2026-12-08), and finds room
 * again once it closed them.
 *
 * Each check is written to stdout:
 *
 *   xqueue_test: <name>: ok
 *   xqueue_test: <name>: FAIL got <value> want <value>
 *
 * followed by "xqueue_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define QNAME  "\\QUEUES\\XQUEUE_TEST"
#define SHNAME "\\SHAREMEM\\XQUEUE_TEST"
/* Warpine's bound on the named queues one process holds (queue_remote.rs). */
#define MAX_PER_PROCESS 64

static HQUEUE extra[MAX_PER_PROCESS + 8];

typedef struct {
    LONG done, queried, asked, closed;
    LONG open_rc, owner_pid, dup_rc, give_rc, write_rc, query_rc, count;
    LONG read_rc, peek_rc, purge_rc, late_write_rc, late_query_rc, close_rc;
    LONG again_rc, again_write_rc;
    ULONG data;
} REPORT;

static int n_checks = 0, n_passed = 0;

static void check( const char *what, long got, long want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "xqueue_test: %s: ok\n", what );
    } else {
        printf( "xqueue_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
    fflush( stdout );
}

static const char *arguments( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static int child( void )
{
    REPORT     *r;
    HQUEUE      hq, hq2;
    PID         owner = 0;
    PVOID       mem;
    REQUESTDATA req;
    ULONG       cb, elem = 0;
    PVOID       pdata;
    BYTE        prio;

    if( DosGetNamedSharedMem( (PPVOID)&r, (PSZ)SHNAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
    r->open_rc = DosOpenQueue( &owner, &hq, (PSZ)QNAME );
    r->owner_pid = owner;
    r->dup_rc = DosCreateQueue( &hq2, QUE_FIFO, (PSZ)QNAME );
    DosAllocSharedMem( &mem, NULL, 64, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE );
    strcpy( (char *)mem, "hello" );
    r->data = (ULONG)mem;
    r->give_rc = DosGiveSharedMem( mem, owner, PAG_READ | PAG_WRITE );
    r->write_rc = DosWriteQueue( hq, 77, 6, mem, 0 );
    r->query_rc = DosQueryQueue( hq, &cb );
    r->count = cb;
    r->queried = 1;
    r->read_rc = DosReadQueue( hq, &req, &cb, &pdata, 0, DCWW_NOWAIT, &prio, 0 );
    r->peek_rc = DosPeekQueue( hq, &req, &cb, &pdata, &elem, DCWW_NOWAIT, &prio, 0 );
    r->purge_rc = DosPurgeQueue( hq );
    /* The parent closes its queue and makes another of the name: this
       one's handle is good for no more than to be closed. */
    r->asked = 1;
    for( cb = 0; !r->closed && cb < 500; cb++ ) DosSleep( 20 );
    r->late_write_rc = DosWriteQueue( hq, 78, 0, NULL, 0 );
    r->late_query_rc = DosQueryQueue( hq, &cb );
    r->close_rc = DosCloseQueue( hq );
    r->again_rc = DosOpenQueue( &owner, &hq, (PSZ)QNAME );
    r->again_write_rc = DosWriteQueue( hq, 79, 0, NULL, 0 );
    DosCloseQueue( hq );
    r->done = 1;
    return 0;
}

int main( void )
{
    REPORT     *r;
    HQUEUE      hq;
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    PID         kid = 0, ended;
    REQUESTDATA req;
    ULONG       cb;
    PVOID       pdata;
    BYTE        prio;
    HEV         hev = 0;
    APIRET      rc;

    if( strcmp( arguments(), "child" ) == 0 ) return child();

    DosAllocSharedMem( (PPVOID)&r, (PSZ)SHNAME, sizeof( REPORT ), PAG_COMMIT | PAG_READ | PAG_WRITE );
    memset( r, 0, sizeof( REPORT ) );
    check( "DosCreateQueue", DosCreateQueue( &hq, QUE_FIFO, (PSZ)QNAME ), NO_ERROR );

    DosCreateEventSem( NULL, &hev, 0, FALSE );
    check( "DosReadQueue before there is an element", DosReadQueue( hq, &req, &cb, &pdata, 0, DCWW_NOWAIT, &prio, hev ), ERROR_QUE_EMPTY );

    DosGetInfoBlocks( &ptib, &ppib );
    DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me );
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    strcpy( args + strlen( me ) + 1, "child" );
    rc = DosExecPgm( NULL, 0, EXEC_ASYNCRESULT, (PSZ)args, NULL, &res, (PSZ)me );
    check( "the child started", rc, NO_ERROR );
    kid = res.codeTerminate;

    check( "  its element posts the semaphore given", DosWaitEventSem( hev, 10000 ), NO_ERROR );
    /* The child counts the element before this process takes it. */
    for( cb = 0; !r->queried && cb < 500; cb++ ) DosSleep( 20 );
    rc = DosReadQueue( hq, &req, &cb, &pdata, 0, DCWW_WAIT, &prio, 0 );
    check( "DosReadQueue of the child's element", rc, NO_ERROR );
    check( "  REQUESTDATA.pid: the child", req.pid, kid );
    check( "  REQUESTDATA.ulData: its event", req.ulData, 77 );
    check( "  its length", cb, 6 );
    check( "  the address it gave", (ULONG)pdata, r->data );
    check( "  the data there", pdata != NULL && strcmp( (char *)pdata, "hello" ) == 0, 1 );
    for( cb = 0; !r->asked && cb < 500; cb++ ) DosSleep( 20 );
    check( "DosCloseQueue", DosCloseQueue( hq ), NO_ERROR );
    check( "DosCreateQueue of the same name", DosCreateQueue( &hq, QUE_FIFO, (PSZ)QNAME ), NO_ERROR );
    r->closed = 1;
    DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &res, &ended, kid );

    check( "the child: DosOpenQueue of the parent's queue", r->open_rc, NO_ERROR );
    check( "  its owner's process id", r->owner_pid, ppib->pib_ulpid );
    check( "  DosCreateQueue of the same name", r->dup_rc, ERROR_QUE_DUPLICATE );
    check( "  DosGiveSharedMem to the owner", r->give_rc, NO_ERROR );
    check( "  DosWriteQueue", r->write_rc, NO_ERROR );
    check( "  DosQueryQueue", r->query_rc, NO_ERROR );
    check( "  -> one element", r->count, 1 );
    check( "  DosReadQueue: not its queue", r->read_rc, ERROR_QUE_PROC_NOT_OWNED );
    check( "  DosPeekQueue: not its queue", r->peek_rc, ERROR_QUE_PROC_NOT_OWNED );
    check( "  DosPurgeQueue: not its queue", r->purge_rc, ERROR_QUE_PROC_NOT_OWNED );
    check( "  DosWriteQueue once it is closed", r->late_write_rc, ERROR_QUE_INVALID_HANDLE );
    check( "  DosQueryQueue once it is closed", r->late_query_rc, ERROR_QUE_INVALID_HANDLE );
    check( "  DosCloseQueue", r->close_rc, NO_ERROR );
    check( "  DosOpenQueue of the new queue", r->again_rc, NO_ERROR );
    check( "  DosWriteQueue to it", r->again_write_rc, NO_ERROR );
    check( "  it ran to the end", r->done, 1 );
    rc = DosReadQueue( hq, &req, &cb, &pdata, 0, DCWW_NOWAIT, &prio, hev );
    check( "DosReadQueue of the new queue", rc, NO_ERROR );
    check( "  only what was written to it", req.ulData, 79 );
    DosCloseQueue( hq );

    {
        char name[48];
        int  n = 0;
        rc = NO_ERROR;
        while( n < MAX_PER_PROCESS + 8 ) {
            sprintf( name, "\\QUEUES\\XQUEUE_TEST\\CAP%d", n );
            rc = DosCreateQueue( &extra[n], QUE_FIFO, (PSZ)name );
            if( rc != NO_ERROR ) break;
            n++;
        }
        check( "named queues one process holds (Warpine's bound)", n, MAX_PER_PROCESS );
        check( "  the next: ERROR_QUE_NO_MEMORY", rc, ERROR_QUE_NO_MEMORY );
        while( n > 0 ) DosCloseQueue( extra[--n] );
        rc = DosCreateQueue( &extra[0], QUE_FIFO, (PSZ)"\\QUEUES\\XQUEUE_TEST\\AGAIN" );
        check( "  closed ones make room again", rc, NO_ERROR );
        if( rc == NO_ERROR ) DosCloseQueue( extra[0] );
    }
    printf( "xqueue_test: done %d/%d\n", n_passed, n_checks );
    return 0;
}
