/* SPDX-License-Identifier: GPL-3.0-or-later */
/* file_thread_test - a thread's file I/O does not hold up its process's
 * other threads (ADR-0168). A second thread reads C:\SLOW.FIF, a host FIFO
 * the integration test feeds a byte only seconds later; meanwhile the main
 * thread creates, writes, reads, queries and deletes another file, all
 * before that byte comes. Two more threads wait on FIFOs whose other end
 * never comes, C:\IDLE.FIF in DosRead and C:\DEAF.FIF in a write-only
 * DosOpen; DosKillThread ends both waits (ADR-0035 addendum). Each check
 * prints an ok / FAIL line, then "done N/M". */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int           passed, total;
static volatile LONG got = -1;      /* the byte the slow read gave */
static volatile int  started;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "file_thread_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

static void APIENTRY slow_reader( ULONG unused )
{
    HFILE hf;
    ULONG action, n = 0;
    char  c = 0;
    (void)unused;
    if( DosOpen( "C:\\SLOW.FIF", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) { got = -2; return; }
    started = 1;
    if( DosRead( hf, &c, 1, &n ) == NO_ERROR && n == 1 ) got = c;
    DosClose( hf );
}

/* Opens `name` with `mode` and, for reading, reads one byte: a wait for a
 * FIFO's other end, which never comes. */
static void APIENTRY endless_wait( ULONG mode )
{
    HFILE hf;
    ULONG action, n;
    char  c;
    const char *name = mode == OPEN_ACCESS_READONLY ? "C:\\IDLE.FIF" : "C:\\DEAF.FIF";
    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                 mode | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) return;
    if( mode == OPEN_ACCESS_READONLY ) DosRead( hf, &c, 1, &n );
    DosClose( hf );
}

/* A thread waiting on a FIFO without its other end ends when killed. */
static int killed_wait_ends( ULONG mode )
{
    TID tid;
    if( DosCreateThread( &tid, endless_wait, mode, 0, 65536 ) != NO_ERROR ) return 0;
    DosSleep( 300 );                 /* in its wait by now */
    return DosKillThread( tid ) == NO_ERROR && DosWaitThread( &tid, DCWW_WAIT ) == NO_ERROR;
}

int main( void )
{
    TID         tid;
    HFILE       hf;
    ULONG       action, n, t0, t1;
    char        buf[ 8 ];
    FILESTATUS3 fs;
    int         i;

    check( "a thread reads the slow file", DosCreateThread( &tid, slow_reader, 0, 0, 65536 ) == NO_ERROR );
    for( i = 0; i < 200 && !started && got != -2; i++ ) DosSleep( 10 );
    DosSleep( 200 );                 /* inside its DosRead by now */
    check( "it waits in DosRead", started && got == -1 );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &t0, sizeof( t0 ) );
    check( "meanwhile this thread creates a file",
           DosOpen( "C:\\QUICK.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_REPLACE_IF_EXISTS | OPEN_ACTION_CREATE_IF_NEW,
                    OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR );
    check( "writes it", DosWrite( hf, "tea", 3, &n ) == NO_ERROR && n == 3 );
    check( "reads it back", DosSetFilePtr( hf, 0, FILE_BEGIN, &n ) == NO_ERROR && DosRead( hf, buf, sizeof( buf ), &n ) == NO_ERROR
           && n == 3 && memcmp( buf, "tea", 3 ) == 0 );
    check( "closes it", DosClose( hf ) == NO_ERROR );
    check( "queries it", DosQueryPathInfo( "C:\\QUICK.TXT", FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR && fs.cbFile == 3 );
    check( "and deletes it", DosDelete( "C:\\QUICK.TXT" ) == NO_ERROR );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &t1, sizeof( t1 ) );
    check( "all while the slow read still waits", got == -1 && t1 - t0 < 1500 );
    check( "the slow read ends with the byte that came", DosWaitThread( &tid, DCWW_WAIT ) == NO_ERROR && got == 'x' );
    check( "a killed thread's read of a FIFO without a writer ends", killed_wait_ends( OPEN_ACCESS_READONLY ) );
    check( "a killed thread's DosOpen of a FIFO without a reader ends", killed_wait_ends( OPEN_ACCESS_WRITEONLY ) );
    printf( "file_thread_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
