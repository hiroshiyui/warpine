/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * loaddll.c - the DLLs of dllload_test, by what the Makefile defines:
 *   SLOW       its initialization takes a while before it is ready
 *   FAILS      its initialization fails (after the while)
 *   PARTNER    its initialization loads this DLL
 *   USES       it imports SLOWA: its initialization asks it whether it is
 *              ready
 *   IMPORTBAD  it imports SLOWBAD, whose initialization fails
 * Each says on standard output when it is terminated.
 */
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define WHILE_MS 300

static volatile int ready, inits;

#ifdef USES
int _System SlowaReady( void );
static int used_ready;
#endif
#ifdef IMPORTBAD
int _System SlowbadReady( void );
#endif

int __dll_initialize( void )
{
    ++inits;
#ifdef SLOW
    DosSleep( WHILE_MS );
#endif
#ifdef PARTNER
    {
        HMODULE h;
        if( DosLoadModule( NULL, 0, PARTNER, &h ) != 0 ) return( 0 );
    }
#endif
#ifdef USES
    used_ready = SlowaReady();
#endif
#ifdef IMPORTBAD
    SlowbadReady();
#endif
#ifdef FAILS
    return( 0 );
#else
    ready = 1;
    return( 1 );
#endif
}

int __dll_terminate( void )
{
    static char line[] = NAME ": terminated\r\n";
    ULONG       n;

    DosWrite( 1, line, sizeof( line ) - 1, &n );
    return( 1 );
}

/* 1: initialized, once. */
int _System READY( void )
{
#ifdef USES
    if( !used_ready ) return( 0 );
#endif
    return( ready && inits == 1 );
}
