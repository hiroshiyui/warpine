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
 * argv, the heap, a far allocation, getenv, sprintf; file I/O through
 * the 16-bit DosOpen / DosRead / DosWrite / DosChgFilePtr / DosClose,
 * stat (DosFindFirst), a directory made, found and removed (DosMkDir,
 * opendir, DosRmDir), rename (DosMove) and remove (DosDelete). The exit
 * code is the number of failures.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <malloc.h>
#include <direct.h>
#include <sys/stat.h>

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
    {
        static const char text[] = "16-bit file I/O through the C runtime";
        FILE        *fp;
        struct stat st;
        DIR         *d;
        struct dirent *e;
        int         seen = 0;

        remove( "NECRT.TXT" );
        fp = fopen( "NECRT.TXT", "w" );
        check( "fopen for writing", fp != NULL, 1 );
        if( fp != NULL ) {
            check( "fwrite", fwrite( text, 1, sizeof( text ) - 1, fp ), sizeof( text ) - 1 );
            check( "fclose", fclose( fp ), 0 );
        }
        fp = fopen( "NECRT.TXT", "r" );
        check( "fopen for reading", fp != NULL, 1 );
        if( fp != NULL ) {
            memset( buf, 0, sizeof( buf ) );
            check( "fread gives the bytes back", fread( buf, 1, sizeof( buf ), fp ), sizeof( text ) - 1 );
            check( "they are the bytes written", strcmp( buf, text ), 0 );
            check( "fseek to offset 7", fseek( fp, 7L, SEEK_SET ), 0 );
            check( "getc there", getc( fp ), text[7] );
            fclose( fp );
        }
        check( "stat finds the file", stat( "NECRT.TXT", &st ), 0 );
        check( "-> its size", (long)st.st_size, (long)( sizeof( text ) - 1 ) );
        check( "mkdir", mkdir( "NECRTDIR" ), 0 );
        check( "rename into it", rename( "NECRT.TXT", "NECRTDIR\\MOVED.TXT" ), 0 );
        d = opendir( "NECRTDIR\\*.*" );
        check( "opendir", d != NULL, 1 );
        if( d != NULL ) {
            while( ( e = readdir( d ) ) != NULL ) {
                if( strcmp( e->d_name, "MOVED.TXT" ) == 0 ) seen = 1;
            }
            closedir( d );
        }
        check( "readdir finds the moved file", seen, 1 );
        check( "remove", remove( "NECRTDIR\\MOVED.TXT" ), 0 );
        check( "rmdir", rmdir( "NECRTDIR" ), 0 );
        check( "the file is gone", fopen( "NECRT.TXT", "r" ) == NULL, 1 );
    }
    printf( "ne_crt_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
