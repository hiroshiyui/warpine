/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pair.c - the DLLs of dll_circle_test: pairs that import from each other
 * (ADR-0253), by what the Makefile defines:
 *   NAME           this DLL's name, as it says it
 *   NUMBER, ASKS   its exports 1 and 2
 *   VALUE          what NUMBER gives
 *   PARTNER        the other one's NUMBER, which it imports
 *   FAILS          its initialization fails
 *   STAND_IN       only NUMBER: what the other is linked with, before this
 *                  one can be
 * Each says on standard output when it is initialized, with what its partner
 * answers then, and when it is terminated.
 */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

ULONG APIENTRY NUMBER( void )
{
    return( VALUE );
}

#ifndef STAND_IN
ULONG APIENTRY PARTNER( void );

/* What the partner gives, called from here. */
ULONG APIENTRY ASKS( void )
{
    return( PARTNER() );
}

static void say( const char *what )
{
    char  line[80];
    ULONG n;

    sprintf( line, "%s: %s, its partner is %u\r\n", NAME, what, (unsigned)PARTNER() );
    DosWrite( 1, line, strlen( line ), &n );
}

int __dll_initialize( void )
{
#ifdef FAILS
    say( "fails" );
    return( 0 );
#else
    say( "initialized" );
    return( 1 );
#endif
}

int __dll_terminate( void )
{
    say( "terminated" );
    return( 1 );
}
#endif
