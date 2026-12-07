/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * calcxx.cpp - calc.idl's example::Calc in C++ (somidl -s xh,xih,xbus),
 * the service som_bus_cxx calls over the bus (and the listener of its
 * signal); the same methods as calc.c.
 */
#include "calc.xih"
#include <stdio.h>
#include <string.h>

int  calc_quit;
char calc_heard[64];

SOM_Scope long SOMLINK calc_Twice( example_Calc *somSelf, Environment *ev, long n )
{
    (void)somSelf; (void)ev;
    return n * 2;
}

SOM_Scope string SOMLINK calc_Describe( example_Calc *somSelf, Environment *ev, example_Point p )
{
    char *text = ( char * )SOMMalloc( 128 );
    (void)somSelf; (void)ev;
    if( text ) snprintf( text, 128, "%s: x=%ld, %lu tags", p.name, p.x, p.tags._length );
    return text;
}

SOM_Scope example_Point SOMLINK calc_Make( example_Calc *somSelf, Environment *ev, string name, example_Colour c )
{
    example_Point p;
    (void)somSelf; (void)ev;
    p.x = ( long )c;
    p.name = ( char * )SOMMalloc( strlen( name ) + 1 );
    if( p.name ) strcpy( p.name, name );
    p.tags._maximum = p.tags._length = 2;
    p.tags._buffer = ( short * )SOMMalloc( 2 * sizeof( short ) );
    if( p.tags._buffer ) { p.tags._buffer[0] = 7; p.tags._buffer[1] = 8; }
    return p;
}

SOM_Scope void SOMLINK calc_Fail( example_Calc *somSelf, Environment *ev )
{
    example_Calc_Refused *r = ( example_Calc_Refused * )SOMMalloc( sizeof( *r ) );
    (void)somSelf;
    if( r ) r->code = 5;
    somSetException( ev, USER_EXCEPTION, ( string )ex_example_Calc_Refused, r );
}

SOM_Scope void SOMLINK calc_Quit( example_Calc *somSelf, Environment *ev )
{
    (void)somSelf; (void)ev;
    calc_quit = 1;
}

SOM_Scope void SOMLINK calc_Bye( example_Calc *somSelf, Environment *ev, string text )
{
    (void)somSelf; (void)ev;
    strncpy( calc_heard, text, sizeof( calc_heard ) - 1 );
}

SOM_Scope long SOMLINK calc_Local( example_Calc *somSelf, Environment *ev, long *n )
{
    (void)somSelf; (void)ev;
    *n = 1;
    return 1;
}
