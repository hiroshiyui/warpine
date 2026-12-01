/*
 * ne_dos_test.c — 16-bit DOSCALLS from a 16-bit OS/2 program built with
 * Open Watcom's 16-bit C runtime (wcl -bt=os2).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Processes, time and errors (ne_proc16.rs): DosGetDateTime, DosSleep,
 * DosGetPrty / DosSetPrty, DosGetPPID, DosErrClass, DosError,
 * DosMemAvail, DosQSysInfo, DosEnterCritSec / DosExitCritSec, DosBeep,
 * DosExecPgm (synchronous, and asynchronous with DosCwait), DosKillProcess.
 * Run as "ne_dos_test child N" it exits with code N; "ne_dos_test wait"
 * sleeps until killed. Output lines are "ne_dos_test: <check>: ok" (or
 * FAIL); the exit code is the failures.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Not in Open Watcom's 1.x headers: the values of the 32-bit ones. */
#define ERRCLASS_NOTFOUND   8
#define HARDERROR_ENABLE    1
#define TC_EXIT             0
#define TC_KILLPROCESS      3
#define DKP_PROCESS         1

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_dos_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_dos_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

/* "prog\0arg1 arg2\0\0", as DosExecPgm takes its arguments. */
static void exec_args( char *buf, const char *prog, const char *args )
{
    strcpy( buf, prog );
    strcpy( buf + strlen( prog ) + 1, args );
    buf[strlen( prog ) + 1 + strlen( args ) + 1] = '\0';
}

int main( int argc, char **argv )
{
    DATETIME    dt;
    USHORT      prty, ppid, cls, act, loc, maxpath;
    ULONG       avail;
    PIDINFO     pi;
    RESULTCODES res;
    PID         child, got;
    char        fail[64], args[128];

    if( argc >= 3 && strcmp( argv[1], "child" ) == 0 ) {
        return atoi( argv[2] );
    }
    if( argc >= 2 && strcmp( argv[1], "wait" ) == 0 ) {
        DosSleep( 10000L );
        return 1;
    }

    check( "DosGetDateTime", DosGetDateTime( &dt ), 0 );
    check( "-> a plausible date", dt.year >= 2024 && dt.month >= 1 && dt.month <= 12, 1 );
    check( "DosSleep", DosSleep( 10L ), 0 );
    check( "DosGetPrty", DosGetPrty( PRTYS_PROCESS, &prty, 0 ), 0 );
    check( "-> regular class", prty >> 8, PRTYC_REGULAR );
    check( "DosSetPrty", DosSetPrty( PRTYS_PROCESS, PRTYC_NOCHANGE, 0, 0 ), 0 );
    DosGetPID( &pi );
    check( "DosGetPPID of this process", DosGetPPID( pi.pid, &ppid ), 0 );
    check( "-> its parent", ppid, pi.pidParent );
    check( "DosGetPPID of another", DosGetPPID( pi.pid + 1, &ppid ), ERROR_INVALID_PROCID );
    check( "DosErrClass", DosErrClass( ERROR_FILE_NOT_FOUND, &cls, &act, &loc ), 0 );
    check( "-> not found", cls, ERRCLASS_NOTFOUND );
    check( "DosError", DosError( HARDERROR_ENABLE ), 0 );
    check( "DosMemAvail", DosMemAvail( &avail ), 0 );
    check( "-> some free memory", avail > 65536L, 1 );
    check( "DosQSysInfo", DosQSysInfo( 0, (PBYTE)&maxpath, sizeof( maxpath ) ), 0 );
    check( "-> the maximum path length", maxpath, 260 );
    check( "DosEnterCritSec", DosEnterCritSec(), 0 );
    check( "DosExitCritSec", DosExitCritSec(), 0 );
    check( "DosBeep", DosBeep( 440, 10 ), 0 );

    exec_args( args, argv[0], "child 7" );
    check( "DosExecPgm (synchronous)", DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, args, NULL, &res, argv[0] ), 0 );
    check( "-> the child's exit code", res.codeResult, 7 );
    check( "-> it ended normally", res.codeTerminate, TC_EXIT );

    exec_args( args, argv[0], "child 9" );
    check( "DosExecPgm (asynchronous)", DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, args, NULL, &res, argv[0] ), 0 );
    child = res.codeTerminate;      /* the child's PID */
    check( "DosCwait", DosCwait( DCWA_PROCESS, DCWW_WAIT, &res, &got, child ), 0 );
    check( "-> that child", got, child );
    check( "-> its exit code", res.codeResult, 9 );

    exec_args( args, argv[0], "wait" );
    DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, args, NULL, &res, argv[0] );
    child = res.codeTerminate;
    check( "DosKillProcess", DosKillProcess( DKP_PROCESS, child ), 0 );
    check( "-> DosCwait sees it end", DosCwait( DCWA_PROCESS, DCWW_WAIT, &res, &got, child ), 0 );
    check( "-> killed", res.codeTerminate, TC_KILLPROCESS );

    printf( "ne_dos_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
