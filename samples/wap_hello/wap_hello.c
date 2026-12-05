/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wap_hello.c - the program of a Warpine Application Package (ADR-0165):
 * `make package` puts it, WAPGREET.DLL (in LIB/) and pkg/WAP.TOML into
 * wap_hello.wap with `wap build`. Run on its own, with the DLL beside it,
 * it checks the DLL answers.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>

const char *WapGreet( void );
ULONG WapAdd( ULONG a, ULONG b );

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "wap_hello: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

int main( void )
{
    check( "the package's DLL greets", strcmp( WapGreet(), "Hello from WAPGREET.DLL" ) == 0 );
    check( "and adds", WapAdd( 40, 2 ) == 42 );
    printf( "wap_hello: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
