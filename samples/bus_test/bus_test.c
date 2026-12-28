/* SPDX-License-Identifier: GPL-3.0-or-later */
/* bus_test - the system message bus (ADR-0166, step 1): this program
 * starts a copy of itself as a service ("bus_test serve") that owns the
 * name org.example.calc, then calls it, hears its signals and checks the
 * errors. Each check prints an ok / FAIL line, then "done N/M".
 *
 * The service answers, on object /calc of interface org.example.Calc:
 *   Twice(long)                -> long, twice it;
 *   Describe(struct Point)     -> string, "<name>: x=<x>, <n> tags";
 *   Fail()                     -> the error org.example.Error.Refused;
 *   Slow()                     -> nothing (the caller times out);
 *   Quit()                     -> void, after signalling Bye(string) on
 *                                 interface org.example.Events, and ends.
 * It owns org.example.other too.
 *
 * "bus_test package", run from a package (ADR-0166, step 2) whose [bus]
 * talks to org.example.calc only, with the service already running: it
 * owns names under its ID only, calls the service but not
 * org.example.other, and a program it starts outside the package
 * ("bus_test probe", in C:\TOOLS) keeps the same limits.
 *
 * "bus_test settings" (ADR-0166, step 4), a PM program with the session's
 * desktop server: after WinSetSysColors, org.warpine.Settings signals
 * ColorsChanged.
 *
 * "bus_test activate" (step 5), with a package providing org.example.calc
 * installed in C:\WARPINE\APPS (its program this one as CALCSVC.EXE):
 * the call starts it.
 *
 * "bus_test pkgcall", run from a package whose [bus] talks to
 * org.example.calc, with that provider installed and not running
 * (ADR-0167 step 2): the broker's launcher starts it for the package,
 * which may start no provider itself.
 *
 * "bus_test nsprobe", run in a mount namespace of its own while the
 * session's broker runs (ADR-0169 step 2): the broker refuses it.
 *
 * "bus_test relaunch", with LATE.WAP installed (its program this one as
 * LATESVC.EXE, providing org.example.late): the provider's first start
 * ends at once, and the broker has it started again for the waiting
 * call.
 *
 * "bus_test broken" (ADR-0223), told by lines of its standard input when
 * the test has killed the session's broker, then the new one's launcher:
 * what waited for the bus ends with an error, a new WrpBusOpen gives a
 * working bus, and a call starts a provider without the launcher. */
#define INCL_DOS
#include <os2.h>
#include <som.h>
#include <stdio.h>
#include <string.h>

#define NAME   "org.example.calc"
#define PATH   "/calc"
#define IFACE  "org.example.Calc"
#define EVENTS "org.example.Events"
#define LATE   "org.example.late"

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "bus_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

struct point {
    long  x;
    char *name;
    struct { unsigned long _maximum, _length; short *_buffer; } tags;
};

static TypeCode point_tc( void )
{
    return TypeCodeNew( tk_struct, "Point", "x", TC_long, "name", TC_string,
                        "tags", TypeCodeNew( tk_sequence, TC_short, 0 ), NULL );
}

/* The service: answer until Quit. Started as the program of a package
 * that provides org.example.calc (step 5: CALCSVC.EXE in CALC.WAP), it
 * owns only that, the name under its ID. */
static int serve( int packaged, const char *name )
{
    HBUS      bus;
    WRPBUSMESSAGE msg = { .cb = sizeof( msg ) };
    any       args, result;
    long      twice;
    char      text[ 128 ];
    char     *ptext = text;

    if( WrpBusOpen( &bus ) != NO_ERROR || WrpBusRequestName( bus, name ) != NO_ERROR
        || ( !packaged && WrpBusRequestName( bus, "org.example.other" ) != NO_ERROR ) ) return 2;
    for( ;; ) {
        if( WrpBusGetMessage( bus, &msg, &args, SEM_INDEFINITE_WAIT ) != NO_ERROR ) return 3;
        if( msg.ulKind != WRPBUS_CALL ) { WrpBusFreeAny( &args ); continue; }
        if( strcmp( msg.szMember, "Twice" ) == 0 && TypeCode_kind( args._type, NULL ) == tk_long ) {
            twice = *( long * )args._value * 2;
            result._type = TC_long;
            result._value = &twice;
            WrpBusReply( bus, msg.ulCall, &result );
        } else if( strcmp( msg.szMember, "Describe" ) == 0 && TypeCode_kind( args._type, NULL ) == tk_struct ) {
            struct point *p = args._value;
            snprintf( text, sizeof( text ), "%s: x=%ld, %lu tags", p->name, p->x, p->tags._length );
            result._type = TC_string;
            result._value = &ptext;
            WrpBusReply( bus, msg.ulCall, &result );
        } else if( strcmp( msg.szMember, "Fail" ) == 0 ) {
            WrpBusReplyError( bus, msg.ulCall, "org.example.Error.Refused", "no" );
        } else if( strcmp( msg.szMember, "Quit" ) == 0 ) {
            strcpy( text, "goodbye" );
            result._type = TC_string;
            result._value = &ptext;
            WrpBusEmit( bus, PATH, EVENTS, "Bye", &result );
            WrpBusReply( bus, msg.ulCall, NULL );
            WrpBusFreeAny( &args );
            WrpBusClose( bus );
            return 0;
        }
        /* Slow: no answer. */
        WrpBusFreeAny( &args );
    }
}

/* LATESVC.EXE in LATE.WAP, providing org.example.late: its first start
 * (no STARTED file in its data folder yet) ends at once without the name,
 * as a provider quitting while a call waits; the next one serves. */
static int late_serve( void )
{
    HFILE  file;
    ULONG  action;
    if( DosOpen( "STARTED", &file, &action, 0, FILE_NORMAL,
                 OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) {
        DosClose( file );
        return 0;
    }
    return serve( 1, LATE );
}

/* A program a package started: it keeps the package's bus policy. */
static int probe( void )
{
    HBUS bus;

    if( WrpBusOpen( &bus ) != NO_ERROR ) return 2;
    return( WrpBusRequestName( bus, "org.example.free" ) == ERROR_ACCESS_DENIED ? 0 : 3 );
}

/* In a package whose [bus] talks to org.example.calc only. */
static int package_checks( void )
{
    HBUS        bus;
    any         args, result;
    long        n = 4;
    APIRET      rc;
    int         i;
    char        cmd[] = "C:\\TOOLS\\BUS_TEST.EXE\0probe\0", failed[ 64 ];
    RESULTCODES child;

    check( "a package opens the bus", WrpBusOpen( &bus ) == NO_ERROR );
    check( "it owns a name under its ID", WrpBusRequestName( bus, "org.example.client.events" ) == NO_ERROR );
    check( "but no other", WrpBusRequestName( bus, "org.example.free" ) == ERROR_ACCESS_DENIED );
    check( "nor Warpine's", WrpBusRequestName( bus, "org.warpine.Shell" ) == ERROR_ACCESS_DENIED );
    args._type = TC_long;
    args._value = &n;
    for( i = 0; i < 100; i++ ) {
        rc = WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 );
        if( rc != ERROR_FILE_NOT_FOUND ) break;
        DosSleep( 50 );
    }
    check( "it calls the name its [bus] lists",
           rc == NO_ERROR && *( long * )result._value == 8 );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    check( "but not another",
           WrpBusCall( bus, "org.example.other", PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_ACCESS_DENIED );
    check( "a program it starts keeps its limits",
           DosExecPgm( failed, sizeof( failed ), EXEC_SYNC, cmd, NULL, &child, "C:\\TOOLS\\BUS_TEST.EXE" ) == NO_ERROR
           && child.codeResult == 0 );
    check( "it ends the service", WrpBusCall( bus, NAME, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    WrpBusClose( bus );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* org.warpine.Settings, served by the desktop server. */
static int settings( void )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    HBUS      bus;
    WRPBUSMESSAGE msg = { .cb = sizeof( msg ) };
    APIRET    rc;
    LONG      colors[] = { SYSCLR_BACKGROUND, 0x00405060L };

    check( "a PM program opens the bus", hmq && WrpBusOpen( &bus ) == NO_ERROR );
    check( "it listens to org.warpine.Settings",
           WrpBusSubscribe( bus, "org.warpine.Settings", "org.warpine.Settings", "ColorsChanged" ) == NO_ERROR );
    check( "WinSetSysColors", WinSetSysColors( HWND_DESKTOP, 0, LCOLF_INDRGB, 0, 2, colors ) );
    /* The desktop server joins the bus at its first change: on a loaded
     * machine that can take a few seconds. */
    rc = WrpBusGetMessage( bus, &msg, NULL, 15000 );
    check( "the desktop signals ColorsChanged",
           rc == NO_ERROR && msg.ulKind == WRPBUS_SIGNAL && strcmp( msg.szMember, "ColorsChanged" ) == 0
           && strcmp( msg.szPath, "/org/warpine/Settings" ) == 0 && msg.szPackage[ 0 ] == '\0' );
    WrpBusClose( bus );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* Activation (step 5): nothing serves org.example.calc; the call starts
 * the installed package that provides it. */
static int activate( void )
{
    HBUS bus;
    any  args, result;
    long n = 21;
    check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
    args._type = TC_long;
    args._value = &n;
    check( "a call starts the package that provides the name, and is answered",
           WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == NO_ERROR
           && *( long * )result._value == 42 );
    WrpBusFreeAny( &result );
    check( "it ends the service", WrpBusCall( bus, NAME, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    check( "a name nothing provides is not found",
           WrpBusCall( bus, "org.example.nobody", PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_FILE_NOT_FOUND );
    WrpBusClose( bus );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* A package's call (ADR-0167 step 2): the broker holds it and its
 * launcher starts the provider, which a package's process cannot. */
static int package_call( void )
{
    HBUS bus;
    any  args, result;
    long n = 21;
    check( "the package's process opens the bus", WrpBusOpen( &bus ) == NO_ERROR );
    args._type = TC_long;
    args._value = &n;
    check( "its call starts the provider through the broker, and is answered",
           WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == NO_ERROR
           && *( long * )result._value == 42 );
    WrpBusFreeAny( &result );
    check( "it ends the service", WrpBusCall( bus, NAME, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    check( "a name outside its talk is not found, and starts nothing",
           WrpBusCall( bus, "org.example.nobody", PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_FILE_NOT_FOUND );
    WrpBusClose( bus );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* A provider that ends while the call waits for it (ADR-0167 step 2,
 * LAUNCH_ENDED): the broker asks its launcher again, and the call is
 * answered by the second start. */
static int relaunch( void )
{
    HBUS bus;
    any  args, result;
    long n = 21;
    check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
    args._type = TC_long;
    args._value = &n;
    check( "a provider that ends at its first start is started again, and answers",
           WrpBusCall( bus, LATE, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == NO_ERROR
           && *( long * )result._value == 42 );
    WrpBusFreeAny( &result );
    check( "it ends the service", WrpBusCall( bus, LATE, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    WrpBusClose( bus );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* What a thread waiting for calls and signals got, and when. */
static volatile APIRET receive_rc;
static volatile ULONG  receive_ended;
static HBUS            broken_bus;

static ULONG ms_now( void )
{
    ULONG ms;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof( ms ) );
    return ms;
}

static VOID APIENTRY receiver( ULONG_PTR unused )
{
    WRPBUSMESSAGE msg = { .cb = sizeof( msg ) };
    (void)unused;
    receive_rc = WrpBusGetMessage( broken_bus, &msg, NULL, SEM_INDEFINITE_WAIT );
    receive_ended = ms_now();
}

/* Say what the test is to kill, and wait until it did (a line). */
static void killed( const char *what )
{
    char line[ 16 ];
    printf( "bus_test: kill %s\n", what );
    fflush( stdout );
    if( !fgets( line, sizeof( line ), stdin ) ) printf( "bus_test: no answer: FAIL\n" );
}

/* Start "bus_test serve" and call it until it owns its name. */
static APIRET serve_and_call( const char *self )
{
    static char cmd[ 300 ];
    char        failed[ 64 ];
    RESULTCODES child;
    any         args, result;
    long        n = 21;
    APIRET      rc;
    int         i;
    size_t      len = strlen( self );
    memset( cmd, 0, sizeof( cmd ) );
    if( len > sizeof( cmd ) - 16 ) return 1;
    memcpy( cmd, self, len );
    strcpy( cmd + len + 1, "serve" );
    rc = DosExecPgm( failed, sizeof( failed ), EXEC_ASYNC, cmd, NULL, &child, self );
    if( rc != NO_ERROR ) return rc;
    args._type = TC_long;
    args._value = &n;
    for( i = 0; i < 200; i++ ) {
        rc = WrpBusCall( broken_bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 );
        if( rc != ERROR_FILE_NOT_FOUND ) break;
        DosSleep( 50 );
    }
    if( rc == NO_ERROR ) {
        if( *( long * )result._value != 42 ) rc = ERROR_INVALID_DATA;
        WrpBusFreeAny( &result );
    }
    return rc;
}

static int broken( const char *self )
{
    TID    tid;
    APIRET rc;
    ULONG  ended;
    any    args, result;
    long   n = 21;

    check( "the bus opens", WrpBusOpen( &broken_bus ) == NO_ERROR );
    check( "its service answers", serve_and_call( self ) == NO_ERROR );
    DosCreateThread( &tid, receiver, 0, 0, 65536 );
    printf( "bus_test: kill the broker in a call\n" );
    fflush( stdout );
    /* Slow is never answered: only the bus's end ends the call. */
    rc = WrpBusCall( broken_bus, NAME, PATH, IFACE, "Slow", NULL, NULL, 60000, NULL, 0 );
    ended = ms_now();
    check( "a call that waits when the broker dies: ERROR_BROKEN_PIPE", rc == ERROR_BROKEN_PIPE );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "and a thread that waits for calls", receive_rc == ERROR_BROKEN_PIPE );
    check( "both at once", ( ended > receive_ended ? ended - receive_ended : receive_ended - ended ) < 2000 );
    check( "the link stays broken", WrpBusRequestName( broken_bus, "org.example.again" ) == ERROR_BROKEN_PIPE
           && WrpBusEmit( broken_bus, PATH, EVENTS, "Bye", NULL ) == ERROR_BROKEN_PIPE );
    check( "WrpBusOpen gives a new one", WrpBusOpen( &broken_bus ) == NO_ERROR );
    check( "which takes the name", WrpBusRequestName( broken_bus, "org.example.again" ) == NO_ERROR );
    check( "a service on the new bus answers", serve_and_call( self ) == NO_ERROR );
    check( "and ends", WrpBusCall( broken_bus, NAME, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    killed( "the launcher" );
    args._type = TC_long;
    args._value = &n;
    rc = WrpBusCall( broken_bus, LATE, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 );
    check( "without its launcher, a call starts the package that provides the name", rc == NO_ERROR && *( long * )result._value == 42 );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    check( "it ends too", WrpBusCall( broken_bus, LATE, PATH, IFACE, "Quit", NULL, NULL, 0, NULL, 0 ) == NO_ERROR );
    check( "a name nobody provides is not found",
           WrpBusCall( broken_bus, "org.example.nobody", PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_FILE_NOT_FOUND );
    WrpBusClose( broken_bus );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

static int ends_with( const char *s, const char *tail )
{
    size_t n = strlen( s ), t = strlen( tail );
    return( n >= t && strcmp( s + n - t, tail ) == 0 );
}

int main( int argc, char *argv[] )
{
    HBUS         bus;
    char         failed[ 64 ], cmd[ 300 ], error[ 64 ];
    RESULTCODES  child;
    PID          pid;
    APIRET       rc;
    any          args, result;
    long         n = 21;
    short        tags[] = { 1, 2, 3 };
    struct point pt;
    WRPBUSMESSAGE msg = { .cb = sizeof( msg ) };
    int          i;
    size_t       len;

    /* As the package's program: argv[0] names its program, or the .WAP a
     * starter named (activation starts the package by its file). */
    if( ends_with( argv[ 0 ], "CALCSVC.EXE" ) || ends_with( argv[ 0 ], "CALC.WAP" ) ) return serve( 1, NAME );
    if( ends_with( argv[ 0 ], "LATESVC.EXE" ) || ends_with( argv[ 0 ], "LATE.WAP" ) ) return late_serve();
    if( argc > 1 && strcmp( argv[ 1 ], "serve" ) == 0 ) return serve( 0, NAME );
    if( argc > 1 && strcmp( argv[ 1 ], "relaunch" ) == 0 ) return relaunch();
    if( argc > 1 && strcmp( argv[ 1 ], "nsprobe" ) == 0 ) {
        /* Run in a mount namespace nobody registered (ADR-0169 step 2). */
        check( "the bus refuses a process of a namespace nobody registered", WrpBusOpen( &bus ) != NO_ERROR );
        printf( "bus_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[ 1 ], "probe" ) == 0 ) return probe();
    if( argc > 1 && strcmp( argv[ 1 ], "package" ) == 0 ) return package_checks();
    if( argc > 1 && strcmp( argv[ 1 ], "settings" ) == 0 ) return settings();
    if( argc > 1 && strcmp( argv[ 1 ], "activate" ) == 0 ) return activate();
    if( argc > 1 && strcmp( argv[ 1 ], "pkgcall" ) == 0 ) return package_call();
    if( argc > 1 && strcmp( argv[ 1 ], "broken" ) == 0 ) return broken( argv[ 0 ] );

    check( "WrpBusOpen opens the session's bus", WrpBusOpen( &bus ) == NO_ERROR );
    check( "a second open gives the same handle", ( { HBUS b2 = 0; WrpBusOpen( &b2 ) == NO_ERROR && b2 == bus; } ) );
    check( "a malformed name is refused", WrpBusRequestName( bus, "nodots" ) == ERROR_INVALID_PARAMETER );
    check( "it hears the service's events",
           WrpBusSubscribe( bus, NAME, EVENTS, NULL ) == NO_ERROR );
    args._type = TC_long;
    args._value = &n;
    check( "a call to nobody fails",
           WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_FILE_NOT_FOUND );

    /* The service: this program again, "serve". */
    len = strlen( argv[ 0 ] );
    memcpy( cmd, argv[ 0 ], len + 1 );
    memcpy( cmd + len + 1, "serve\0", 7 );
    rc = DosExecPgm( failed, sizeof( failed ), EXEC_ASYNCRESULT, cmd, NULL, &child, argv[ 0 ] );
    check( "it starts the service", rc == NO_ERROR );
    for( i = 0; i < 100; i++ ) {
        rc = WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 );
        if( rc != ERROR_FILE_NOT_FOUND ) break;
        DosSleep( 50 );
    }
    check( "Twice(21) is answered 42",
           rc == NO_ERROR && TypeCode_kind( result._type, NULL ) == tk_long && *( long * )result._value == 42 );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    check( "the service's name is not this program's to take", WrpBusRequestName( bus, NAME ) == ERROR_DUP_NAME );

    pt.x = -7;
    pt.name = "origin";
    pt.tags._maximum = pt.tags._length = 3;
    pt.tags._buffer = tags;
    args._type = point_tc();
    args._value = &pt;
    rc = WrpBusCall( bus, NAME, PATH, IFACE, "Describe", &args, &result, 0, NULL, 0 );
    check( "a struct with a string and a sequence crosses",
           rc == NO_ERROR && TypeCode_kind( result._type, NULL ) == tk_string
           && strcmp( *( char ** )result._value, "origin: x=-7, 3 tags" ) == 0 );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    TypeCode_free( args._type, NULL );

    error[ 0 ] = '\0';
    rc = WrpBusCall( bus, NAME, PATH, IFACE, "Fail", NULL, &result, 0, error, sizeof( error ) );
    check( "an error answered comes back by name",
           rc == ERROR_GEN_FAILURE && strcmp( error, "org.example.Error.Refused" ) == 0 );
    check( "a call nobody answers times out",
           WrpBusCall( bus, NAME, PATH, IFACE, "Slow", NULL, &result, 300, NULL, 0 ) == ERROR_TIMEOUT );
    check( "an unsupported value is refused",
           ( args._type = TC_any, args._value = &result,
             WrpBusCall( bus, NAME, PATH, IFACE, "Twice", &args, &result, 0, NULL, 0 ) == ERROR_INVALID_PARAMETER ) );

    rc = WrpBusCall( bus, NAME, PATH, IFACE, "Quit", NULL, &result, 0, NULL, 0 );
    check( "Quit is answered", rc == NO_ERROR && TypeCode_kind( result._type, NULL ) == tk_void );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    rc = WrpBusGetMessage( bus, &msg, &result, 5000 );
    check( "its Bye signal arrives",
           rc == NO_ERROR && msg.ulKind == WRPBUS_SIGNAL && strcmp( msg.szMember, "Bye" ) == 0
           && strcmp( msg.szInterface, EVENTS ) == 0 && strcmp( *( char ** )result._value, "goodbye" ) == 0 );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    check( "the service ended well",
           DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &child, &pid, child.codeTerminate ) == NO_ERROR && child.codeResult == 0 );
    check( "nothing more arrives", WrpBusGetMessage( bus, &msg, NULL, 0 ) == ERROR_TIMEOUT );
    check( "WrpBusClose closes it", WrpBusClose( bus ) == NO_ERROR && WrpBusClose( bus ) == ERROR_INVALID_HANDLE );
    printf( "bus_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
