/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * som_bus_cxx - som_bus_test in C++: the same checks through the C++
 * bindings somidl -s xbus writes (calc_bus.xh): the service's skeleton
 * calls the object's member functions, and the calls go through the
 * proxy class example_Calc_BusProxy. Each check prints an ok / FAIL line,
 * then "done N/M".
 */
#define INCL_DOS
#include <os2.h>
#include "calc_bus.xh"
#include <stdio.h>
#include <string.h>

#define NAME "example.calc"
#define PATH "/calc"

extern int  calc_quit;
extern char calc_heard[64];

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "som_bus_cxx: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

/* The service: an example::Calc object answering until Quit. */
static int serve( void )
{
    HBUS          bus;
    WRPBUSMESSAGE msg;
    any           args;
    example_Calc *calc = new example_Calc;

    msg.cb = sizeof( msg );
    if( !calc || WrpBusOpen( &bus ) != NO_ERROR || WrpBusRequestName( bus, NAME ) != NO_ERROR ) return 2;
    while( !calc_quit ) {
        if( WrpBusGetMessage( bus, &msg, &args, SEM_INDEFINITE_WAIT ) != NO_ERROR ) return 3;
        if( !example_Calc_BusDispatch( bus, &msg, &args, calc ) ) WrpBusFreeAny( &args );
    }
    example_Calc_BusEmit_Bye( bus, PATH, ( string )"goodbye" );
    WrpBusClose( bus );
    delete calc;
    return 0;
}

int main( int argc, char *argv[] )
{
    HBUS          bus;
    char          failed[ 64 ], cmd[ 300 ], error[ 64 ];
    RESULTCODES   child;
    PID           pid;
    APIRET        rc;
    long          twice = 0;
    short         tags[] = { 1, 2, 3 };
    example_Point pt, made;
    string        text = NULL;
    any           args, result;
    WRPBUSMESSAGE msg;
    example_Calc *listener;
    int           i;
    size_t        len;

    if( argc > 1 && strcmp( argv[ 1 ], "serve" ) == 0 ) return serve();

    msg.cb = sizeof( msg );
    check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
    check( "it hears example.Calc's signals", example_Calc_BusSubscribe( bus, NAME ) == NO_ERROR );
    len = strlen( argv[ 0 ] );
    memcpy( cmd, argv[ 0 ], len + 1 );
    memcpy( cmd + len + 1, "serve\0", 7 );
    check( "it starts the service",
           DosExecPgm( failed, sizeof( failed ), EXEC_ASYNCRESULT, cmd, NULL, &child, argv[ 0 ] ) == NO_ERROR );
    example_Calc_BusProxy calc( bus, NAME, PATH );
    for( i = 0; i < 100; i++ ) {
        rc = calc.Twice( 21, &twice );
        if( rc != ERROR_FILE_NOT_FOUND ) break;
        DosSleep( 50 );
    }
    check( "the proxy's Twice(21) is 42", rc == NO_ERROR && twice == 42 );

    pt.x = -7;
    pt.name = ( string )"origin";
    pt.tags._maximum = pt.tags._length = 3;
    pt.tags._buffer = tags;
    rc = calc.Describe( pt, &text );
    check( "a struct goes, a string comes back the caller's",
           rc == NO_ERROR && text && strcmp( text, "origin: x=-7, 3 tags" ) == 0 );
    if( rc == NO_ERROR ) SOMFree( text );

    rc = calc.Make( ( string )"corner", example_blue, &made );
    check( "a struct comes back, an enum went",
           rc == NO_ERROR && made.x == ( long )example_blue && strcmp( made.name, "corner" ) == 0
           && made.tags._length == 2 && made.tags._buffer[ 1 ] == 8 );
    if( rc == NO_ERROR ) { SOMFree( made.name ); SOMFree( made.tags._buffer ); }

    error[ 0 ] = '\0';
    rc = WrpBusCall( bus, NAME, PATH, example_Calc_BUS_INTERFACE, "Fail", NULL, &result, 0, error, sizeof( error ) );
    check( "an exception comes back as an error of its name",
           rc == ERROR_GEN_FAILURE && strcmp( error, "example.Calc.Refused" ) == 0 );
    check( "the proxy returns it as a general failure", calc.Fail() == ERROR_GEN_FAILURE );
    rc = WrpBusCall( bus, NAME, PATH, example_Calc_BUS_INTERFACE, "Local", NULL, &result, 0, error, sizeof( error ) );
    check( "a nobus method is not on the bus",
           rc == ERROR_GEN_FAILURE && strcmp( error, "org.warpine.Error.UnknownMethod" ) == 0 );
    args._type = TC_string;
    args._value = &text;
    text = ( string )"21";
    rc = WrpBusCall( bus, NAME, PATH, example_Calc_BUS_INTERFACE, "Twice", &args, &result, 0, error, sizeof( error ) );
    check( "arguments of another type are refused",
           rc == ERROR_GEN_FAILURE && strcmp( error, "org.warpine.Error.InvalidArgs" ) == 0 );

    check( "Quit is answered", calc.Quit() == NO_ERROR );
    listener = new example_Calc;
    rc = WrpBusGetMessage( bus, &msg, &args, 5000 );
    check( "the Bye signal reaches this program's object",
           rc == NO_ERROR && listener && example_Calc_BusDispatch( bus, &msg, &args, listener )
           && strcmp( calc_heard, "goodbye" ) == 0 );
    check( "the service ended well",
           DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &child, &pid, child.codeTerminate ) == NO_ERROR && child.codeResult == 0 );
    delete listener;
    WrpBusClose( bus );
    printf( "som_bus_cxx: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
