/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pipe_block_test.c - a thread blocked writing to a full anonymous pipe
 * can still be stopped, under Warpine (ADR-0035 addendum)
 *
 *   1. A writer thread writes 4 KB blocks into an anonymous pipe nobody
 *      reads; once the pipe is full its DosWrite waits. DosKillThread
 *      ends it there: DosWaitThread returns.
 *   2. A second writer blocks the same way; closing the pipe's read end
 *      makes its DosWrite return ERROR_BROKEN_PIPE.
 *   3. A reader waits at an empty pipe; closing the handle it reads makes
 *      its DosRead return ERROR_INVALID_HANDLE.
 *
 * Each check is written to stdout:
 *
 *   pipe_block_test: <name>: ok
 *   pipe_block_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pipe_block_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define BLOCK 4096

static HFILE         hw;
static volatile ULONG written = 0;
static volatile ULONG last_rc = 0;
static volatile int   returned = 0;
static int n_checks = 0, n_passed = 0;

static void check( const char *what, long got, long want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pipe_block_test: %s: ok\n", what );
    } else {
        printf( "pipe_block_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
    fflush( stdout );
}

/* Write until a write fails: blocks once the pipe is full. */
static void APIENTRY writer( ULONG arg )
{
    static char block[BLOCK];
    ULONG       actual;
    APIRET      rc;

    (void)arg;
    memset( block, 'w', sizeof( block ) );
    for( ;; ) {
        rc = DosWrite( hw, block, sizeof( block ), &actual );
        if( rc != NO_ERROR ) break;
        written += actual;
    }
    last_rc = rc;
    returned = 1;
}

/* Read once: blocks, for nobody writes. */
static void APIENTRY reader( ULONG hr )
{
    char  c;
    ULONG actual;

    last_rc = DosRead( (HFILE)hr, &c, 1, &actual );
}

int main( void )
{
    HFILE  hr;
    TID    tid;
    ULONG  actual;
    APIRET rc;

    /* 1. Killed while blocked. */
    DosCreatePipe( &hr, &hw, BLOCK );
    DosCreateThread( &tid, writer, 0, 0, 65536 );
    DosSleep( 500 );
    check( "the writer filled the pipe", written >= BLOCK, 1 );
    rc = DosWaitThread( &tid, DCWW_NOWAIT );
    check( "... and waits in DosWrite", rc, ERROR_THREAD_NOT_TERMINATED );
    check( "DosKillThread on it", DosKillThread( tid ), NO_ERROR );
    rc = DosWaitThread( &tid, DCWW_WAIT );
    check( "it ended (DosWaitThread)", rc, NO_ERROR );
    check( "... without its DosWrite returning to it", returned, 0 );
    DosClose( hr );
    DosClose( hw );

    /* 2. Its reader gone while it waits. */
    written = 0;
    DosCreatePipe( &hr, &hw, BLOCK );
    DosCreateThread( &tid, writer, 0, 0, 65536 );
    DosSleep( 500 );
    check( "a second writer filled its pipe", written >= BLOCK, 1 );
    DosClose( hr );
    rc = DosWaitThread( &tid, DCWW_WAIT );
    check( "it ended once the reader closed", rc, NO_ERROR );
    check( "... its DosWrite returning ERROR_BROKEN_PIPE", last_rc, ERROR_BROKEN_PIPE );
    DosClose( hw );

    /* 3. The handle it reads closed while it waits. */
    last_rc = NO_ERROR;
    DosCreatePipe( &hr, &hw, BLOCK );
    DosCreateThread( &tid, reader, hr, 0, 65536 );
    DosSleep( 500 );
    rc = DosWaitThread( &tid, DCWW_NOWAIT );
    check( "a reader waits at an empty pipe", rc, ERROR_THREAD_NOT_TERMINATED );
    DosClose( hr );
    /* Were it to wait on, a byte would end it. */
    DosSleep( 1000 );
    DosWrite( hw, "x", 1, &actual );
    rc = DosWaitThread( &tid, DCWW_WAIT );
    check( "it ended once its handle was closed", rc, NO_ERROR );
    check( "... its DosRead returning ERROR_INVALID_HANDLE", last_rc, ERROR_INVALID_HANDLE );
    DosClose( hw );

    printf( "pipe_block_test: done %d/%d\n", n_passed, n_checks );
    return 0;
}
