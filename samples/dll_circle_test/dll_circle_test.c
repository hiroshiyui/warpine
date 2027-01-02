/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * dll_circle_test.c - DLLs that import from each other (ADR-0253):
 *   - a pair loads, and each calls the other, whichever is asked for;
 *   - the one asked for is initialized last and terminated first;
 *   - each stays while the program uses either, and both go then;
 *   - when one's initialization fails, neither stays.
 * With STARTED it is a program that imports one of the pair itself.
 * "dll_circle_test threads": two threads load and free the two of a pair at
 * the same time, over and over.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int failed;

static void check( const char *what, int ok )
{
    printf( "%s %s\n", ok ? "ok  " : "FAIL", what );
    if( !ok ) failed = 1;
}

#ifdef STARTED
ULONG APIENTRY PairaNumber( void );
ULONG APIENTRY PairaAsks( void );

int main( void )
{
    setvbuf( stdout, NULL, _IONBF, 0 );
    check( "a program starts with a pair it imports", PairaNumber() == 1 && PairaAsks() == 2 );
    printf( "dll_circle_start: %s\n", failed ? "FAILED" : "done" );
    return( failed );
}
#else
typedef ULONG APIENTRY number_fn( void );

static int loaded( const char *name )
{
    HMODULE h;
    return( DosQueryModuleHandle( (PSZ)name, &h ) == 0 );
}

static APIRET load( const char *name, HMODULE *h )
{
    *h = 0;
    return( DosLoadModule( NULL, 0, (PSZ)name, h ) );
}

/* What export `ordinal` of `h` gives; 0 without one. */
static ULONG ask( HMODULE h, ULONG ordinal )
{
    PFN fn;
    return( DosQueryProcAddr( h, ordinal, NULL, &fn ) == 0 ? ((number_fn *)fn)() : 0 );
}

#define ROUNDS 40

#ifdef __WATCOMC__
#define ULONG_PTR ULONG /* WE's is 64-bit */
#endif

/* What a thread loads, in every round, and what it found wrong. */
typedef struct { const char *name; ULONG number; APIRET expected; ULONG wrong; } LOADER;

static void APIENTRY loads( ULONG_PTR param )
{
    LOADER *l = (LOADER *)param;
    HMODULE h;
    int i;

    for( i = 0; i < ROUNDS; i++ ) {
        if( load( l->name, &h ) != l->expected ) l->wrong++;
        else if( h != 0 && (ask( h, 1 ) != l->number || ask( h, 2 ) != 3 - l->number || DosFreeModule( h ) != 0) ) l->wrong++;
    }
}

static int at_once( const char *first, const char *second, APIRET expected )
{
    LOADER l[2];
    TID tid[2];
    int i;

    for( i = 0; i < 2; i++ ) {
        l[i].name = i == 0 ? first : second;
        l[i].number = i + 1;
        l[i].expected = expected;
        l[i].wrong = 0;
        if( DosCreateThread( &tid[i], loads, (ULONG_PTR)&l[i], 0, 65536 ) != 0 ) return( 0 );
    }
    for( i = 0; i < 2; i++ ) DosWaitThread( &tid[i], DCWW_WAIT );
    return( l[0].wrong == 0 && l[1].wrong == 0 && !loaded( first ) && !loaded( second ) );
}

int main( int argc, char **argv )
{
    HMODULE a, b;

    setvbuf( stdout, NULL, _IONBF, 0 );

    if( argc > 1 && strcmp( argv[1], "threads" ) == 0 ) {
        check( "two threads load the two of a pair", at_once( "PAIRA", "PAIRB", 0 ) );
        check( "neither gets one of a pair that fails", at_once( "BADA", "BADB", ERROR_INIT_ROUTINE_FAILED ) );
        printf( "dll_circle_test: %s\n", failed ? "FAILED" : "done" );
        return( failed );
    }

    check( "one of a pair loads", load( "PAIRA", &a ) == 0 && a != 0 );
    check( "and the other with it", DosQueryModuleHandle( (PSZ)"PAIRB", &b ) == 0 && b != a );
    check( "each calls the other", ask( a, 1 ) == 1 && ask( a, 2 ) == 2 && ask( b, 1 ) == 2 && ask( b, 2 ) == 1 );
    check( "only a load of its own can be freed", DosFreeModule( b ) == ERROR_INVALID_ACCESS );
    check( "both go with the load", DosFreeModule( a ) == 0 && !loaded( "PAIRA" ) && !loaded( "PAIRB" ) );

    check( "the other way round too", load( "PAIRB", &b ) == 0 && ask( b, 2 ) == 1 && load( "PAIRA", &a ) == 0 );
    check( "both stay while the program uses one", DosFreeModule( b ) == 0 && loaded( "PAIRB" ) && ask( a, 2 ) == 2 );
    check( "and go then", DosFreeModule( a ) == 0 && !loaded( "PAIRA" ) && !loaded( "PAIRB" ) );

    check( "one fails: the pair does not load", load( "BADA", &a ) == ERROR_INIT_ROUTINE_FAILED && a == 0 );
    check( "nor stays anything of it", !loaded( "BADA" ) && !loaded( "BADB" ) );
    check( "nor by the other one's name", load( "BADB", &b ) == ERROR_INIT_ROUTINE_FAILED && !loaded( "BADA" ) && !loaded( "BADB" ) );

    printf( "dll_circle_test: %s\n", failed ? "FAILED" : "done" );
    return( failed );
}
#endif
