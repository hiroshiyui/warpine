/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * login_share_test.c - shared memory, a shared semaphore and a named queue
 * between two programs started on their own (ADR-0049 / ADR-0050 / ADR-0163
 * addenda 2026-12-11): no Warpine parent passes them anything, so they meet
 * only through the login session's tables and segments.
 *
 * Run it twice, each as its own `warpine` process:
 *
 *   login_share_test owner     makes \SHAREMEM\LOGINSHR, the shared event
 *                              semaphores \SEM32\LOGINSHR\READY and \DONE
 *                              and the queue \QUEUES\LOGINSHR, posts READY,
 *                              then waits for the visitor's queue element
 *                              and its DONE
 *   login_share_test visitor   waits for READY, reads and answers in the
 *                              block, writes an element pointing into it
 *                              to the queue and posts DONE
 *   login_share_test stranger  run in a private session
 *                              (WARPINE_SESSION=private) while the owner
 *                              waits: it finds none of them
 *
 * The mode is the command line's argument (the second string at
 * pib_pchcmd). Each check is written to stdout:
 *
 *   login_share_test: <mode>: <name>: ok
 *   login_share_test: <mode>: <name>: FAIL got <value> want <value>
 *
 * followed by "login_share_test: <mode>: done <passed>/<total>". The exit
 * code is the number of failures.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define BLOCK      "\\SHAREMEM\\LOGINSHR"
#define SEM_READY  "\\SEM32\\LOGINSHR\\READY"
#define SEM_DONE   "\\SEM32\\LOGINSHR\\DONE"
#define QUEUE      "\\QUEUES\\LOGINSHR"
#define EVENT      0x4C53UL
#define WAIT_MS    30000UL

typedef struct {
    char greeting[32];
    char answer[32];
} SHARED;

static const char *mode = "";
static int n_checks = 0, n_passed = 0;

static void check( const char *name, int ok, ULONG got, ULONG want )
{
    n_checks++;
    if( ok ) {
        n_passed++;
        printf( "login_share_test: %s: %s: ok\n", mode, name );
    } else {
        printf( "login_share_test: %s: %s: FAIL got %lu want %lu\n", mode, name, got, want );
    }
    fflush( stdout );
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *command_args( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static int owner( void )
{
    PVOID       mem = NULL;
    SHARED     *sh;
    HEV         ready = 0, done = 0;
    HQUEUE      hq = 0;
    REQUESTDATA req;
    ULONG       len = 0, rc;
    PVOID       data = NULL;
    BYTE        prio = 0;

    rc = DosAllocSharedMem( &mem, BLOCK, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT );
    check( "DosAllocSharedMem", rc == NO_ERROR, rc, NO_ERROR );
    if( rc != NO_ERROR ) return 1;
    sh = (SHARED *)mem;
    strcpy( sh->greeting, "hello login" );
    rc = DosCreateQueue( &hq, QUE_FIFO, QUEUE );
    check( "DosCreateQueue", rc == NO_ERROR, rc, NO_ERROR );
    rc = DosCreateEventSem( SEM_DONE, &done, 0, FALSE );
    check( "DosCreateEventSem DONE", rc == NO_ERROR, rc, NO_ERROR );
    rc = DosCreateEventSem( SEM_READY, &ready, 0, TRUE );
    check( "DosCreateEventSem READY, posted", rc == NO_ERROR, rc, NO_ERROR );
    printf( "login_share_test: owner: ready\n" );
    fflush( stdout );

    rc = DosReadQueue( hq, &req, &len, &data, 0, DCWW_WAIT, &prio, 0 );
    check( "DosReadQueue: the visitor's element", rc == NO_ERROR && req.ulData == EVENT, rc, NO_ERROR );
    check( "the element points into the block", data == (PVOID)sh->answer && len == sizeof( sh->answer ),
           (ULONG)data, (ULONG)sh->answer );
    rc = DosWaitEventSem( done, WAIT_MS );
    check( "DosWaitEventSem DONE: the visitor posted it", rc == NO_ERROR, rc, NO_ERROR );
    check( "the visitor's answer in the block", strcmp( sh->answer, "seen" ) == 0, 0, 0 );

    DosCloseEventSem( ready );
    DosCloseEventSem( done );
    DosCloseQueue( hq );
    DosFreeMem( mem );
    return 0;
}

static int visitor( void )
{
    PVOID   mem = NULL;
    SHARED *sh;
    HEV     ready = 0, done = 0;
    HQUEUE  hq = 0;
    PID     pid = 0;
    ULONG   rc = ERROR_SEM_NOT_FOUND, waited;

    /* The owner may not have started yet. */
    for( waited = 0; waited < WAIT_MS; waited += 50 ) {
        rc = DosOpenEventSem( SEM_READY, &ready );
        if( rc == NO_ERROR ) break;
        DosSleep( 50 );
    }
    check( "DosOpenEventSem READY, the other program's", rc == NO_ERROR, rc, NO_ERROR );
    if( rc != NO_ERROR ) return 1;
    rc = DosWaitEventSem( ready, WAIT_MS );
    check( "DosWaitEventSem READY: posted by the owner", rc == NO_ERROR, rc, NO_ERROR );
    rc = DosGetNamedSharedMem( &mem, BLOCK, PAG_READ | PAG_WRITE );
    check( "DosGetNamedSharedMem: the other program's block", rc == NO_ERROR, rc, NO_ERROR );
    if( rc != NO_ERROR ) return 1;
    sh = (SHARED *)mem;
    check( "the owner's greeting", strcmp( sh->greeting, "hello login" ) == 0, 0, 0 );
    strcpy( sh->answer, "seen" );
    rc = DosOpenQueue( &pid, &hq, QUEUE );
    check( "DosOpenQueue: the other program's queue", rc == NO_ERROR, rc, NO_ERROR );
    if( rc == NO_ERROR ) {
        rc = DosWriteQueue( hq, EVENT, sizeof( sh->answer ), sh->answer, 0 );
        check( "DosWriteQueue", rc == NO_ERROR, rc, NO_ERROR );
        DosCloseQueue( hq );
    }
    rc = DosOpenEventSem( SEM_DONE, &done );
    check( "DosOpenEventSem DONE", rc == NO_ERROR, rc, NO_ERROR );
    rc = DosPostEventSem( done );
    check( "DosPostEventSem DONE", rc == NO_ERROR, rc, NO_ERROR );
    DosCloseEventSem( done );
    DosCloseEventSem( ready );
    DosFreeMem( mem );
    return 0;
}

static int stranger( void )
{
    PVOID  mem = NULL;
    HEV    ready = 0;
    HQUEUE hq = 0;
    PID    pid = 0;
    ULONG  rc;

    rc = DosOpenEventSem( SEM_READY, &ready );
    check( "DosOpenEventSem READY: not in a private session", rc == ERROR_SEM_NOT_FOUND, rc, ERROR_SEM_NOT_FOUND );
    rc = DosGetNamedSharedMem( &mem, BLOCK, PAG_READ );
    check( "DosGetNamedSharedMem: not in a private session", rc == ERROR_FILE_NOT_FOUND, rc, ERROR_FILE_NOT_FOUND );
    rc = DosOpenQueue( &pid, &hq, QUEUE );
    check( "DosOpenQueue: not in a private session", rc == ERROR_QUE_NAME_NOT_EXIST, rc, ERROR_QUE_NAME_NOT_EXIST );
    return 0;
}

int main( void )
{
    const char *args = command_args();
    int failed;

    while( *args == ' ' ) args++;
    if( strcmp( args, "owner" ) == 0 ) {
        mode = "owner";
        failed = owner();
    } else if( strcmp( args, "visitor" ) == 0 ) {
        mode = "visitor";
        failed = visitor();
    } else if( strcmp( args, "stranger" ) == 0 ) {
        mode = "stranger";
        failed = stranger();
    } else {
        printf( "usage: login_share_test owner|visitor|stranger\n" );
        return 1;
    }
    printf( "login_share_test: %s: done %d/%d\n", mode, n_passed, n_checks );
    return n_checks - n_passed + failed;
}
