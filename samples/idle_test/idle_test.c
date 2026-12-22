/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * idle_test.c - a program that only waits
 *
 * One thread waits in each of the calls a program waits in, for ever: an
 * event semaphore (private and shared), a mutex, a muxwait list, a queue,
 * an unnamed pipe, a named pipe's connection, another thread's end and
 * DosSleep; thread 1 waits in WinGetMsg. The program then writes
 * "idle_test: <n> threads wait". The integration test measures the host's
 * CPU time and wake-ups meanwhile (ADR-0222) and ends it.
 *
 * A wait that cannot start or that ends writes "<name> FAIL: rc <n>".
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WIN
#include <os2.h>
#include <stdio.h>

#define WAITERS     9
#define FOREVER_MS  3600000UL
#define SETTLE_MS   300

static HEV    never, never_shared;
static HMTX   taken;
static HMUX   mux;
static HQUEUE queue;
static HFILE  pipe_read, pipe_write;
static HPIPE  named;
static TID    sleeper_tid;

static void ended( const char *name, APIRET rc )
{
    printf( "%s FAIL: rc %lu\n", name, rc );
    fflush( stdout );
}

static void ready( const char *name, APIRET rc )
{
    if( rc != NO_ERROR ) ended( name, rc );
}

static VOID APIENTRY waiter( ULONG kind )
{
    ULONG       n = 0;
    PVOID       data;
    BYTE        priority, byte;
    REQUESTDATA request;
    TID         tid;
    switch( kind ) {
    case 0: ended( "DosSleep", DosSleep( FOREVER_MS ) ); break;
    case 1: ended( "DosWaitEventSem", DosWaitEventSem( never, SEM_INDEFINITE_WAIT ) ); break;
    case 2: ended( "DosWaitEventSem (shared)", DosWaitEventSem( never_shared, SEM_INDEFINITE_WAIT ) ); break;
    case 3: ended( "DosRequestMutexSem", DosRequestMutexSem( taken, SEM_INDEFINITE_WAIT ) ); break;
    case 4: ended( "DosWaitMuxWaitSem", DosWaitMuxWaitSem( mux, SEM_INDEFINITE_WAIT, &n ) ); break;
    case 5: ended( "DosReadQueue", DosReadQueue( queue, &request, &n, &data, 0, DCWW_WAIT, &priority, 0 ) ); break;
    case 6: ended( "DosRead", DosRead( pipe_read, &byte, 1, &n ) ); break;
    case 7: ended( "DosConnectNPipe", DosConnectNPipe( named ) ); break;
    case 8: tid = sleeper_tid; ended( "DosWaitThread", DosWaitThread( &tid, DCWW_WAIT ) ); break;
    }
}

int main( void )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    QMSG      q;
    SEMRECORD rec;
    TID       tid;
    ULONG     i;

    ready( "WinCreateMsgQueue", hmq ? NO_ERROR : 1 );
    ready( "an event", DosCreateEventSem( NULL, &never, 0, FALSE ) );
    ready( "a shared event", DosCreateEventSem( NULL, &never_shared, DC_SEM_SHARED, FALSE ) );
    ready( "a mutex", DosCreateMutexSem( NULL, &taken, 0, TRUE ) );
    rec.hsemCur = (HSEM)never;
    rec.ulUser = 0;
    ready( "a muxwait list", DosCreateMuxWaitSem( NULL, &mux, 1, &rec, DCMW_WAIT_ANY ) );
    ready( "a queue", DosCreateQueue( &queue, QUE_FIFO, "\\QUEUES\\IDLETEST" ) );
    ready( "a pipe", DosCreatePipe( &pipe_read, &pipe_write, 4096 ) );
    ready( "a named pipe", DosCreateNPipe( "\\PIPE\\IDLETEST", &named, NP_ACCESS_DUPLEX, NP_WAIT | 1, 512, 512, 0 ) );
    for( i = 0; i < WAITERS; i++ ) {
        ready( "a thread", DosCreateThread( &tid, waiter, i, 0, 16384 ) );
        if( i == 0 ) sleeper_tid = tid;
    }
    DosSleep( SETTLE_MS );
    printf( "idle_test: %d threads wait\n", WAITERS + 1 );
    fflush( stdout );
    while( WinGetMsg( hab, &q, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &q );
    ended( "WinGetMsg", 0 );
    return 1;
}
