/*
 * ne_crt_test.c — a 16-bit OS/2 program built with Open Watcom's 16-bit C
 * runtime (wcl -bt=os2), small and large memory models (ADR-0134).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * The runtime's start-up reads AX / BX (the environment), calls
 * DosGetHugeShift, DosGetMachineMode, DosGetVersion, DosGetPID, grows
 * DGROUP with DosReallocSeg (the large model allocates far segments with
 * DosAllocSeg), asks for the DBCS vector, the codepage and the handle
 * type of stdout, then printf writes through DosWrite. Checks: argc /
 * argv, the heap, a far allocation, getenv, sprintf; the exit code is the
 * number of failures.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <malloc.h>

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_crt_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_crt_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

int main( int argc, char **argv )
{
    char            *p;
    char __far      *f;
    char            buf[64];
    int             i;

    check( "argc counts the program and two arguments", argc, 3 );
    check( "argv[1] is the first argument", argc > 1 && strcmp( argv[1], "one" ) == 0, 1 );
    check( "argv[2] is the second", argc > 2 && strcmp( argv[2], "two" ) == 0, 1 );
    p = malloc( 2000 );
    check( "malloc gives memory", p != NULL, 1 );
    if( p != NULL ) {
        for( i = 0; i < 2000; i++ ) p[i] = (char)i;
        for( i = 0; i < 2000 && p[i] == (char)i; i++ ) ;
        check( "the heap keeps what is written", i, 2000 );
        free( p );
    }
    f = _fmalloc( 30000 );
    check( "_fmalloc gives far memory", f != NULL, 1 );
    if( f != NULL ) {
        _fmemset( f, 0x5A, 30000 );
        check( "far memory keeps what is written", f[29999], 0x5A );
        _ffree( f );
    }
    check( "getenv finds PATH", getenv( "PATH" ) != NULL, 1 );
    sprintf( buf, "%d-%s-%lx", 42, "x", 0x12345L );
    check( "sprintf formats", strcmp( buf, "42-x-12345" ), 0 );
    printf( "ne_crt_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
