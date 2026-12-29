/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * we_missing_test.c - WE modules that need what Warpine lacks
 *
 * Built three times (we.mk), each as a program or a DLL that says it runs:
 *
 *   we_needs.exe, WE_NEEDS.DLL   import PMGPI.366 (GpiCorrelateChain)
 *   we_nowhere.exe, WE_NOWHR.DLL import NOWHERE.7, a DLL that is nowhere
 *
 * None of them may start (ADR-0245). we_missing_test.exe, which needs
 * nothing that is missing, tries to: DosExecPgm and DosLoadModule must
 * fail with ERROR_INVALID_ORDINAL, or ERROR_FILE_NOT_FOUND for the DLL
 * without its module, and DosQueryProcAddr must not find what only 32-bit
 * programs have.
 *
 * Run: warpine we_missing_test.exe, on drive C beside the others.
 */
#define INCL_DOSPROCESS
#define INCL_DOSMODULEMGR
#define INCL_DOSERRORS
#define INCL_DOSMEMMGR
#define INCL_WINPROGRAMLIST
#define INCL_WINERRORS
#include <os2.h>
#include <stdio.h>

#ifdef NEEDS
extern ULONG APIENTRY NEEDS( ULONG ulFirst );

ULONG APIENTRY NeedsCall( void )
{
    return NEEDS( 1 );
}

int main( void )
{
    printf( "we_missing_test: FAIL a program ran that needs what is missing\n" );
    return (int)NeedsCall();
}
#else
static void check( const char *pszName, ULONG ulGot, ULONG ulWant )
{
    if( ulGot == ulWant )
        printf( "ok   %s\n", pszName );
    else
        printf( "FAIL %s: got %u want %u\n", pszName, (unsigned)ulGot, (unsigned)ulWant );
}

static APIRET load( const char *pszModule )
{
    HMODULE hmod = NULLHANDLE;
    char    achFail[64];

    return DosLoadModule( (PSZ)achFail, sizeof achFail, (PSZ)pszModule, &hmod );
}

static APIRET ask( const char *pszModule, ULONG ulOrdinal, const char *pszName )
{
    HMODULE hmod = NULLHANDLE;
    PFN     pfn = NULL;
    char    achFail[64];
    APIRET  rc = DosLoadModule( (PSZ)achFail, sizeof achFail, (PSZ)pszModule, &hmod );

    return rc != NO_ERROR ? 10000 + rc : DosQueryProcAddr( hmod, ulOrdinal, (PSZ)pszName, &pfn );
}

/* WinStartApp's answer, 0 for a program it does not start, and the error.
 * Not imported: a program that imports PMWIN is a PM program. */
static ULONG start_app( const char *pszName )
{
    typedef HAPP ( APIENTRY *PFNSTART )( HWND, PPROGDETAILS, PSZ, PVOID, ULONG );
    typedef ERRORID ( APIENTRY *PFNERROR )( HAB );
    HMODULE     hmodWin = NULLHANDLE, hmodShl = NULLHANDLE;
    PFN         pfnStart = NULL, pfnError = NULL;
    PROGDETAILS pd = { 0 };
    char        achFail[64];

    pd.Length = sizeof pd;
    pd.progt.progc = PROG_DEFAULT;
    pd.pszExecutable = (PSZ)pszName;
    if( DosLoadModule( (PSZ)achFail, sizeof achFail, (PSZ)"PMWIN", &hmodWin ) != NO_ERROR
        || DosLoadModule( (PSZ)achFail, sizeof achFail, (PSZ)"PMSHAPI", &hmodShl ) != NO_ERROR
        || DosQueryProcAddr( hmodShl, 0, (PSZ)"WinStartApp", &pfnStart ) != NO_ERROR
        || DosQueryProcAddr( hmodWin, 0, (PSZ)"WinGetLastError", &pfnError ) != NO_ERROR )
        return 1;
    if( ( (PFNSTART)(PVOID)pfnStart )( NULLHANDLE, &pd, NULL, NULL, 0 ) != NULLHANDLE )
        return 2;
    return ERRORIDERROR( ( (PFNERROR)(PVOID)pfnError )( NULLHANDLE ) );
}

/* Where the next block of memory would be. */
static PVOID next_block( void )
{
    PVOID pv = NULL;

    if( DosAllocMem( &pv, 0x10000, PAG_READ | PAG_WRITE ) == NO_ERROR )
        DosFreeMem( pv );
    return pv;
}

int main( void )
{
    PVOID       pvBefore;
    WRPVERSION  ver = { sizeof ver, 0, 0, 0 };
    RESULTCODES rcResult = { 0, 0 };
    char        achFail[64];

    check( "DosExecPgm refuses the program", DosExecPgm( (PSZ)achFail, sizeof achFail, EXEC_SYNC, NULL, NULL, &rcResult,
                                                         (PSZ)"we_needs.exe" ), ERROR_INVALID_ORDINAL );
    check( "WinStartApp too", start_app( "we_needs.exe" ), PMERR_INVALID_APPL );
    pvBefore = next_block();
    check( "DosLoadModule refuses the DLL", load( "WE_NEEDS" ), ERROR_INVALID_ORDINAL );
    check( "and the one without its module", load( "WE_NOWHR" ), ERROR_FILE_NOT_FOUND );
    check( "and the first once more", load( "WE_NEEDS" ), ERROR_INVALID_ORDINAL );
    check( "their memory is given back", next_block() == pvBefore, TRUE );
    check( "PMGPI.366 is not found", ask( "PMGPI", 366, NULL ), ERROR_INVALID_ORDINAL );
    check( "PMGPI.356 is", ask( "PMGPI", 356, NULL ), NO_ERROR );
    check( "RexxStart is not, for a WE program", ask( "REXX", 0, "RexxStart" ), ERROR_INVALID_NAME );
    check( "DosFlatToSel is not", ask( "DOSCALLS", 425, NULL ), ERROR_INVALID_ORDINAL );
    check( "DosSleep is", ask( "DOSCALLS", 0, "DosSleep" ), NO_ERROR );
    check( "WrpQueryVersion tells whose they are", WrpQueryVersion( &ver ), NO_ERROR );
    printf( "we_missing_test: done, on Warpine %u.%u.%u\n", ver.ulMajor, ver.ulMinor, ver.ulPatch );
    return 0;
}
#endif
