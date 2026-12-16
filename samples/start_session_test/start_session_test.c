/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * samples/start_session_test: CMD's START sessions on the session's
 * desktop (round eight C1). A CMD.EXE in a window starts two sessions,
 * `START "First" ... hold` and `START "Second" ... hold`, then a third
 * that lists the session's switch list (`list FILE`), and waits (`wait`).
 *
 * - hold: keeps its window open until the end semaphore is posted.
 * - list FILE: waits for "First" and "Second" in the switch list, checks
 *   each is a windowed VIO session (PROG_WINDOWABLEVIO) of its own
 *   process, writes ok/FAIL lines to FILE, then posts the end semaphore.
 * - wait: keeps CMD.EXE from ending until the end semaphore is posted.
 */
#define INCL_DOSSEMAPHORES
#define INCL_DOSPROCESS
#define INCL_DOSERRORS
#define INCL_WINSWITCHLIST
#define INCL_WINPROGRAMLIST
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define END_SEM   "\\SEM32\\STARTSES\\END"
#define HOLD_MS   30000UL
#define LIST_MS   20000UL
#define POLL_MS   200UL
#define MAX_ITEMS 64

/* The end semaphore: made by whichever comes first, opened by the rest. */
static HEV end_sem( void )
{
    HEV h = 0;
    APIRET rc = DosCreateEventSem( END_SEM, &h, 0, FALSE );
    if( rc == ERROR_DUPLICATE_NAME ) {
        h = 0;
        rc = DosOpenEventSem( END_SEM, &h );
    }
    return rc == NO_ERROR ? h : 0;
}

static int wait_for_end( void )
{
    HEV h = end_sem();
    if( h == 0 ) return 1;
    return DosWaitEventSem( h, HOLD_MS ) == NO_ERROR ? 0 : 2;
}

/* The entry titled `title`, or NULL. */
static SWENTRY *find( SWBLOCK *list, const char *title )
{
    ULONG i;
    for( i = 0; i < list->cswentry; i++ ) {
        if( strcmp( list->aswentry[i].swctl.szSwtitle, title ) == 0 ) return &list->aswentry[i];
    }
    return NULL;
}

static int do_list( const char *file )
{
    ULONG size = sizeof( SWBLOCK ) + MAX_ITEMS * sizeof( SWENTRY );
    SWBLOCK *list = malloc( size );
    SWENTRY *first = NULL, *second = NULL;
    ULONG waited = 0;
    FILE *out;
    int fails = 0;
    HEV h = end_sem();

    if( list == NULL ) return 1;
    while( waited < LIST_MS ) {
        memset( list, 0, size );
        if( WinQuerySwitchList( 0, list, size ) > 0 ) {
            first = find( list, "First" );
            second = find( list, "Second" );
            if( first != NULL && second != NULL ) break;
        }
        DosSleep( POLL_MS );
        waited += POLL_MS;
    }
    out = fopen( file, "w" );
    if( out != NULL ) {
#define CHECK( c, what ) do { if( c ) fprintf( out, "ok %s\n", what ); \
                              else { fprintf( out, "FAIL %s\n", what ); fails++; } } while( 0 )
        CHECK( first != NULL, "the First session is in the session's switch list" );
        CHECK( second != NULL, "the Second session is in the session's switch list" );
        if( first != NULL && second != NULL ) {
            CHECK( first->swctl.bProgType == PROG_WINDOWABLEVIO, "First is a windowed VIO session" );
            CHECK( second->swctl.bProgType == PROG_WINDOWABLEVIO, "Second is a windowed VIO session" );
            CHECK( first->swctl.idProcess != second->swctl.idProcess, "each session is a process of its own" );
            CHECK( first->swctl.hwnd != second->swctl.hwnd, "each session has a window of its own" );
        }
        fprintf( out, "start_session_test: %d failed\n", fails );
        fclose( out );
    }
    free( list );
    if( h != 0 ) DosPostEventSem( h );
    return fails;
}

int main( int argc, char **argv )
{
    if( argc >= 2 && strcmp( argv[1], "hold" ) == 0 ) return wait_for_end();
    if( argc >= 2 && strcmp( argv[1], "wait" ) == 0 ) return wait_for_end();
    if( argc >= 3 && strcmp( argv[1], "list" ) == 0 ) return do_list( argv[2] );
    printf( "usage: start_session_test hold | wait | list FILE\n" );
    return 1;
}
