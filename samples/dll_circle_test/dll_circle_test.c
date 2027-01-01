/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * dll_circle_test.c - DLLs that import from each other (ADR-0253):
 *   - a pair loads, and each calls the other, whichever is asked for;
 *   - the one asked for is initialized last and terminated first;
 *   - each stays while the program uses either, and both go then;
 *   - when one's initialization fails, neither stays.
 * With STARTED it is a program that imports one of the pair itself.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>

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

int main( void )
{
    HMODULE a, b;

    setvbuf( stdout, NULL, _IONBF, 0 );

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
