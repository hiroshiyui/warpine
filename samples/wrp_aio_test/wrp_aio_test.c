/* SPDX-License-Identifier: GPL-3.0-or-later */
/* wrp_aio_test - asynchronous I/O through a completion queue (ADR-0185,
 * Warpine's own): file reads at offsets, an anonymous pipe and a loopback
 * socket pair, all through one queue whose event semaphore
 * DosWaitMuxWaitSem waits for; then a read cancelled by closing its queue.
 * Each check prints an ok / FAIL line, then "done N/M". */
#define INCL_DOS
#include <os2.h>
#include <os2/warpine.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "wrp_aio_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

/* Collect completions until `want` came (or a wait fails); each is stored
 * by its tag (1 to 8). */
static WRPIOCOMPLETION done[9];

static int collect( HIOQ q, int want )
{
    WRPIOCOMPLETION got[8];
    ULONG n, i;
    int seen = 0;
    while( seen < want ) {
        if( WrpIoWait( q, got, 8, &n, 5000 ) != NO_ERROR ) return 0;
        for( i = 0; i < n; i++ ) {
            if( got[i].ulTag < 9 ) done[got[i].ulTag] = got[i];
            seen++;
        }
    }
    return 1;
}

static void request( WRPIOREQ *r, ULONG op, ULONG h, void *buf, ULONG cb, LONG off, ULONG tag )
{
    r->ulOp = op;
    r->hHandle = h;
    r->ulBuffer = (ULONG)buf;
    r->cbBuffer = cb;
    r->lOffset = off;
    r->ulTag = tag;
}

int main( void )
{
    static const char content[] = "0123456789ABCDEF";
    char head[8], middle[8], piped[16], received[16];
    HFILE hf, rd, wr;
    ULONG action, n, posts, which;
    HEV hev, other;
    HMUX mux;
    SEMRECORD recs[2];
    HIOQ q, q2;
    WRPIOREQ reqs[4];
    int srv, cli, conn = -1;
    struct sockaddr_in sa;
    int len = sizeof( sa );

    /* A file to read back. */
    if( DosOpen( "C:\\AIO.DAT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) {
        printf( "wrp_aio_test: cannot create C:\\AIO.DAT\n" );
        return 1;
    }
    DosWrite( hf, (PVOID)content, 16, &n );
    check( "DosCreatePipe", DosCreatePipe( &rd, &wr, 4096 ) == NO_ERROR );
    check( "DosCreateEventSem", DosCreateEventSem( NULL, &hev, 0, FALSE ) == NO_ERROR
                                && DosCreateEventSem( NULL, &other, 0, FALSE ) == NO_ERROR );
    check( "WrpIoOpenQueue", WrpIoOpenQueue( &q, 8, hev ) == NO_ERROR );
    check( "a depth above WRPIO_MAX_DEPTH is refused",
           WrpIoOpenQueue( &q2, WRPIO_MAX_DEPTH + 1, 0 ) == ERROR_INVALID_PARAMETER );

    /* Two reads of the file at offsets, and one of the empty pipe. */
    request( &reqs[0], WRPIO_READ, hf, middle, 8, 4, 1 );
    request( &reqs[1], WRPIO_READ, hf, head, 4, 0, 2 );
    request( &reqs[2], WRPIO_READ, rd, piped, sizeof( piped ), WRPIO_POSITION, 3 );
    check( "WrpIoSubmit takes three requests", WrpIoSubmit( q, reqs, 3, &n ) == NO_ERROR && n == 3 );

    /* The queue's semaphore wakes a muxwait. */
    recs[0].hsemCur = (HSEM)other;
    recs[0].ulUser = 0;
    recs[1].hsemCur = (HSEM)hev;
    recs[1].ulUser = 1;
    check( "DosCreateMuxWaitSem", DosCreateMuxWaitSem( NULL, &mux, 2, recs, DCMW_WAIT_ANY ) == NO_ERROR );
    check( "DosWaitMuxWaitSem wakes for the queue",
           DosWaitMuxWaitSem( mux, 5000, &which ) == NO_ERROR && which == 1 );
    check( "the two file reads complete first", collect( q, 2 ) );
    check( "a read at offset 4", done[1].ulResult == NO_ERROR && done[1].cbDone == 8 && memcmp( middle, "456789AB", 8 ) == 0 );
    check( "a read at offset 0", done[2].ulResult == NO_ERROR && done[2].cbDone == 4 && memcmp( head, "0123", 4 ) == 0 );
    check( "nothing more yet: the pipe is empty", WrpIoWait( q, done, 1, &n, 0 ) == ERROR_TIMEOUT );
    DosQueryEventSem( hev, &posts );
    check( "the semaphore was posted", posts >= 2 );
    DosResetEventSem( hev, &posts );

    /* A write to the pipe gives the waiting read its data. */
    request( &reqs[0], WRPIO_WRITE, wr, (void *)"ping", 4, WRPIO_POSITION, 4 );
    check( "WrpIoSubmit a pipe write", WrpIoSubmit( q, reqs, 1, &n ) == NO_ERROR && n == 1 );
    check( "the pipe write and read complete", collect( q, 2 ) );
    check( "the read got the written bytes", done[3].ulResult == NO_ERROR && done[3].cbDone == 4
                                             && memcmp( piped, "ping", 4 ) == 0 && done[4].cbDone == 4 );

    /* A loopback socket pair: a receive waiting, then a send. */
    check( "sock_init", sock_init() == 0 );
    srv = socket( PF_INET, SOCK_STREAM, 0 );
    cli = socket( PF_INET, SOCK_STREAM, 0 );
    memset( &sa, 0, sizeof( sa ) );
    sa.sin_family = AF_INET;
    sa.sin_addr.s_addr = htonl( INADDR_LOOPBACK );
    check( "a loopback connection", bind( srv, (struct sockaddr *)&sa, sizeof( sa ) ) == 0
           && getsockname( srv, (struct sockaddr *)&sa, &len ) == 0 && listen( srv, 1 ) == 0
           && connect( cli, (struct sockaddr *)&sa, sizeof( sa ) ) == 0 && ( conn = accept( srv, NULL, NULL ) ) >= 0 );
    request( &reqs[0], WRPIO_RECV, conn, received, sizeof( received ), WRPIO_POSITION, 5 );
    request( &reqs[1], WRPIO_SEND, cli, (void *)"over tcp", 8, WRPIO_POSITION, 6 );
    check( "WrpIoSubmit a receive and a send", WrpIoSubmit( q, reqs, 2, &n ) == NO_ERROR && n == 2 );
    check( "both complete", collect( q, 2 ) );
    check( "the receive got the sent bytes", done[5].ulResult == 0 && done[5].cbDone == 8
                                             && memcmp( received, "over tcp", 8 ) == 0 && done[6].cbDone == 8 );

    /* Closing the queue ends a read still waiting on the empty pipe. */
    request( &reqs[0], WRPIO_READ, rd, piped, sizeof( piped ), WRPIO_POSITION, 7 );
    check( "a read waits", WrpIoSubmit( q, reqs, 1, &n ) == NO_ERROR && n == 1 && WrpIoWait( q, done, 1, &n, 200 ) == ERROR_TIMEOUT );
    check( "WrpIoCloseQueue", WrpIoCloseQueue( q ) == NO_ERROR );
    check( "the closed queue is gone", WrpIoWait( q, done, 1, &n, 0 ) == ERROR_INVALID_HANDLE );

    soclose( conn );
    soclose( cli );
    soclose( srv );
    DosClose( hf );
    DosDelete( "C:\\AIO.DAT" );
    printf( "wrp_aio_test: done %d/%d\n", passed, total );
    return passed == total ? 0 : 1;
}
