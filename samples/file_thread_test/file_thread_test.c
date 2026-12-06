/* SPDX-License-Identifier: GPL-3.0-or-later */
/* file_thread_test - a thread's file I/O does not hold up its process's
 * other threads (ADR-0168). A second thread reads C:\SLOW.FIF, a host FIFO
 * the integration test feeds a byte only seconds later; meanwhile the main
 * thread creates, writes, reads, queries and deletes another file, all
 * before that byte comes. Each check prints an ok / FAIL line, then
 * "done N/M". */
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
    printf( "file_thread_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
