/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * dllload_test.c - DLLs loaded from any thread, and loads that fail
 * (ADR-0219):
 *   - two threads load one DLL: it is initialized once, and neither gets
 *     its handle before that is done;
 *   - two threads load two DLLs, each ready when its own load returns;
 *   - a DLL is loaded while another thread initializes one it imports;
 *   - two threads load a DLL whose initialization fails: neither gets it;
 *   - a DLL importing one whose initialization fails leaves neither
 *     loaded, and does so again;
 *   - two DLLs whose initializations load each other, on two threads: both
 *     loads end;
 *   - the last free of a DLL unloads the one it imports, but not while the
 *     program uses that one.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WINPROGRAMLIST
#define INCL_WINLOAD
#include <os2.h>
#include <stdio.h>

typedef int _System ready_fn( void );

typedef struct {
    const char *name;
    HMODULE     hmod;
    APIRET      rc;
    int         ready;
} LOAD;

static int failed;

static void check( const char *what, int ok )
{
    printf( "%s %s\n", ok ? "ok  " : "FAIL", what );
    if( !ok ) failed = 1;
}

/* Load the DLL and ask it at once whether it is ready. */
static void _System load( ULONG arg )
{
    LOAD *l = (LOAD *)arg;
    PFN   fn;

    l->hmod = 0;
    l->ready = 0;
    l->rc = DosLoadModule( NULL, 0, (PSZ)l->name, &l->hmod );
    if( l->rc == 0 && DosQueryProcAddr( l->hmod, 1, NULL, &fn ) == 0 )
        l->ready = ((ready_fn *)fn)();
}

/* `other` on a thread of its own, `mine` on this one after `ms`. */
static void load_both( LOAD *other, ULONG ms, LOAD *mine )
{
    TID tid;

    if( DosCreateThread( &tid, load, (ULONG)other, 0, 65536 ) != 0 ) {
        check( "DosCreateThread", 0 );
        return;
    }
    DosSleep( ms );
    load( (ULONG)mine );
    DosWaitThread( &tid, DCWW_WAIT );
}

static int loaded( const char *name )
{
    HMODULE h;
    return( DosQueryModuleHandle( (PSZ)name, &h ) == 0 );
}

int main( void )
{
    LOAD a, b;

    setvbuf( stdout, NULL, _IONBF, 0 );

    a.name = b.name = "SLOWA";
    load_both( &a, 100, &b );
    check( "two threads load one DLL: both get it", a.rc == 0 && b.rc == 0 && a.hmod == b.hmod );
    check( "it was ready for both, initialized once", a.ready && b.ready );
    check( "freed twice, it goes", DosFreeModule( a.hmod ) == 0 && loaded( "SLOWA" )
           && DosFreeModule( a.hmod ) == 0 && !loaded( "SLOWA" ) );

    a.name = "SLOWA";
    b.name = "SLOWB";
    load_both( &a, 0, &b );
    check( "two threads load two DLLs: each ready", a.ready && b.ready && a.hmod != b.hmod );
    DosFreeModule( a.hmod );
    DosFreeModule( b.hmod );

    a.name = "SLOWA";
    b.name = "USER";
    load_both( &a, 100, &b );
    check( "a DLL waits for the import another thread initializes", a.ready && b.ready );
    check( "the import stays while a DLL uses it", DosFreeModule( a.hmod ) == 0 && loaded( "SLOWA" ) );
    check( "and goes with it", DosFreeModule( b.hmod ) == 0 && !loaded( "SLOWA" ) && !loaded( "USER" ) );

    b.name = "USER";
    load( (ULONG)&b );
    a.name = "SLOWA";
    load( (ULONG)&a );
    check( "an import the program loaded too stays", DosFreeModule( b.hmod ) == 0 && loaded( "SLOWA" )
           && DosFreeModule( a.hmod ) == 0 && !loaded( "SLOWA" ) );

    a.name = b.name = "SLOWBAD";
    load_both( &a, 100, &b );
    check( "two threads load a DLL that fails: neither gets it",
           a.rc == ERROR_INIT_ROUTINE_FAILED && b.rc == ERROR_INIT_ROUTINE_FAILED && a.hmod == 0 && b.hmod == 0
           && !loaded( "SLOWBAD" ) );

    a.name = "IMPBAD";
    load( (ULONG)&a );
    check( "a DLL whose import fails does not load", a.rc == ERROR_INIT_ROUTINE_FAILED );
    check( "nor stays anything of it", !loaded( "IMPBAD" ) && !loaded( "SLOWBAD" ) );
    load( (ULONG)&a );
    check( "nor does it load again", a.rc == ERROR_INIT_ROUTINE_FAILED && !loaded( "IMPBAD" ) );

    a.name = "CIRCLEA";
    b.name = "CIRCLEB";
    load_both( &a, 0, &b );
    check( "DLLs that load each other on two threads both load", a.rc == 0 && b.rc == 0 && a.ready && b.ready );

    printf( "dllload_test: %s\n", failed ? "FAILED" : "done" );
    return( failed );
}
