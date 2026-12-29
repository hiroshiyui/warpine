/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * missing_call_test.c - a 32-bit program that needs what Warpine lacks
 *
 * It imports DOSCALLS.114 (DosSuppressPopUps) and calls of a DLL that is
 * nowhere, by ordinal and by name (ADR-0245). It starts all the same, asks
 * DosQueryProcAddr for calls that are there and calls that are not, in
 * each kind of module, and then makes one of its missing calls:
 *
 *   missing_call_test.exe            DOSCALLS.114
 *   missing_call_test.exe module     NOWHERE.7, by ordinal
 *   missing_call_test.exe name       NOWHERE.GoneByName, by name
 *   missing_call_test.exe thread     DOSCALLS.114, from a second thread
 *   missing_call_test.exe exit       DOSCALLS.114, from an exit-list routine
 *
 * The program ends there: its exit-list routine runs with TC_EXCEPTION and
 * nothing after the call does. With WARPINE_MISSING_CALLS=fail the call
 * answers with an error, or 0, and the program goes on.
 *
 * Output, one line per check: "missing_call_test: <name>: ok" or
 * "...: FAIL got <value> want <value>".
 *
 * Run: warpine samples/missing_call_test/missing_call_test.exe
 */
#define INCL_DOSPROCESS
#define INCL_DOSMODULEMGR
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* The Makefile says what they are imported from. */
extern ULONG APIENTRY MissingCall( ULONG ulFirst );
extern ULONG APIENTRY GoneByOrdinal( ULONG ulFirst );
extern ULONG APIENTRY GoneByName( ULONG ulFirst );

static void check( const char *pszName, ULONG ulGot, ULONG ulWant )
{
    if( ulGot == ulWant )
        printf( "missing_call_test: %s: ok\n", pszName );
    else
        printf( "missing_call_test: %s: FAIL got %lu want %lu\n", pszName, (unsigned long)ulGot, (unsigned long)ulWant );
}

/* What DosQueryProcAddr says of an ordinal, or of a name, of a module. */
static ULONG ask( const char *pszModule, ULONG ulOrdinal, const char *pszName )
{
    HMODULE hmod = NULLHANDLE;
    PFN     pfn = NULL;
    char    achFail[64];
    APIRET  rc = DosLoadModule( (PSZ)achFail, sizeof achFail, (PSZ)pszModule, &hmod );

    if( rc != NO_ERROR )
        return 10000 + rc;
    rc = DosQueryProcAddr( hmod, ulOrdinal, (PSZ)pszName, &pfn );
    return ( rc == NO_ERROR ) == ( pfn != NULL ) ? rc : 20000;
}

static BOOL fExiting;

static VOID APIENTRY at_exit( ULONG ulTermCode )
{
    check( fExiting ? "the exit list goes on, at the end" : "the exit list runs, after an exception",
           ulTermCode, fExiting ? TC_EXIT : TC_EXCEPTION );
    fflush( stdout );
    DosExitList( EXLST_EXIT, NULL );
}

static ULONG ulAnswer;

static VOID APIENTRY on_a_thread( ULONG ulParameter )
{
    ulAnswer = MissingCall( ulParameter );
}

/* The last routine added is the first to run; at_exit must still run after
 * it. It leaves printf alone: a routine starts on the initial stack again,
 * where the C runtime keeps its own data. */
static VOID APIENTRY at_exit_calls( ULONG ulTermCode )
{
    static char achOk[]   = "missing_call_test: answered 1 to an exit routine\n";
    static char achFail[] = "missing_call_test: FAIL what an exit routine was answered\n";
    ULONG       cb;

    if( ulTermCode == TC_EXIT && MissingCall( 1 ) == ERROR_INVALID_FUNCTION )
        DosWrite( 1, achOk, sizeof achOk - 1, &cb );
    else
        DosWrite( 1, achFail, sizeof achFail - 1, &cb );
    DosExitList( EXLST_EXIT, NULL );
}

int main( int argc, char **argv )
{
    const char *pszMode = argc > 1 ? argv[1] : "";
    TID         tid = 0;

    check( "DOSCALLS.114 is not found", ask( "DOSCALLS", 114, NULL ), ERROR_INVALID_ORDINAL );
    check( "nor by its name", ask( "DOSCALLS", 0, "DosSuppressPopUps" ), ERROR_INVALID_NAME );
    check( "DOSCALLS.229 is", ask( "DOSCALLS", 229, NULL ), NO_ERROR );
    check( "PMGPI.366 is not", ask( "PMGPI", 366, NULL ), ERROR_INVALID_ORDINAL );
    check( "PMGPI.356 is", ask( "PMGPI", 356, NULL ), NO_ERROR );
    check( "VIOCALLS.4 is not", ask( "VIOCALLS", 4, NULL ), ERROR_INVALID_ORDINAL );
    check( "VioWrtTTY is", ask( "VIOCALLS", 0, "VioWrtTTY" ), NO_ERROR );
    check( "KBDCALLS.6 is not", ask( "KBDCALLS", 6, NULL ), ERROR_INVALID_ORDINAL );
    check( "KbdFlushBuffer is", ask( "KBDCALLS", 0, "KbdFlushBuffer" ), NO_ERROR );
    check( "MOUCALLS.5 is not", ask( "MOUCALLS", 5, NULL ), ERROR_INVALID_ORDINAL );
    check( "MouOpen is", ask( "MOUCALLS", 17, NULL ), NO_ERROR );

    DosExitList( EXLST_ADD, at_exit );
    printf( "missing_call_test: the call\n" );
    fflush( stdout );
    if( strcmp( pszMode, "exit" ) == 0 )
    {
        fExiting = TRUE;
        DosExitList( EXLST_ADD, at_exit_calls );
        DosExit( EXIT_PROCESS, 0 );    /* main's return would close stdout first */
    }
    if( strcmp( pszMode, "module" ) == 0 )
        ulAnswer = GoneByOrdinal( 1 );
    else if( strcmp( pszMode, "name" ) == 0 )
        ulAnswer = GoneByName( 1 );
    else if( strcmp( pszMode, "thread" ) == 0 )
    {
        DosCreateThread( &tid, on_a_thread, 1, CREATE_READY, 16384 );
        DosWaitThread( &tid, DCWW_WAIT );
    }
    else
        ulAnswer = MissingCall( 1 );
    printf( "missing_call_test: answered %lu\n", (unsigned long)ulAnswer );
    DosExitList( EXLST_REMOVE, at_exit );
    return 0;
}
