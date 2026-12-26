/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * pm_xcountry_test — the session's country reaches its running programs
 * (round nine S6, WrpSetSessionCountry, WARPINE.44).
 *
 * The program starts itself again as a child (the argument "child" in
 * pib_pchcmd, never in argv), each with a PM message queue. The parent
 * changes the session's country to Germany's (49); the child, already
 * running, sees it in DosQueryCtryInfo within a few of its messages, with
 * its formats (day-month-year, '.' between the date's parts), and a
 * second child started afterwards gets it too, from the desktop server.
 * Then the parent sets a locale of several aspects at once
 * (WrpSetSessionLocale, WARPINE.57, ADR-0233): France, with Japan's dates;
 * a program it starts by WinStartApp has that in its LANG and LC_TIME, not
 * what the parent's own environment says.
 *
 * "pm_xcountry_test say LOCALE" waits and sets that locale, for a test that
 * looks at what else follows it (the process manager, ADR-0237).
 *
 * Each check is written to stdout:
 *
 *   pm_xcountry_test: <name>: ok
 *   pm_xcountry_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_xcountry_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_DOSNLS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define SHARED_NAME   "\\SHAREMEM\\WARPINE_XCOUNTRY"
#define ID_POLL       1
#define POLL_MS       100
#define WAIT_POLLS    100         /* 10 s for the other program */
#define GERMANY       49
#define FRANCE        33
#define YMD           2
#define DMY           1           /* COUNTRYINFO's fsDateFmt: day-month-year */

typedef APIRET (APIENTRY *SETCOUNTRY)( ULONG );
typedef ULONG  (APIENTRY *HOSTLOCALE)( VOID );
typedef APIRET (APIENTRY *SETLOCALE)( PCSZ );

typedef struct {
    LONG child_ready;           /* a child's queue is up (1 first, 2 late) */
    LONG country_set;           /* the parent changed the session's */
    LONG child_country;         /* what the first child then saw */
    LONG child_date_fmt;
    LONG child_date_sep;
    LONG late_country;          /* what the late child saw */
    LONG mixed_country;         /* what the first saw of the several aspects */
    LONG mixed_date_fmt;
    LONG app_seen;              /* the WinStartApp program wrote these */
    char app_lang[16], app_time[16];
    LONG stop;
} SHARED;

static HAB     hab;
static HWND    frame, client;
static SHARED *sh;
static int     role;            /* 0 parent, 1 first child, 2 late child, 3 by WinStartApp */
static int     step = 0;
static int     waited = 0;
static int     n_checks = 0, n_passed = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, LONG got, LONG want )
{
    char line[200];
    if( got == want ) {
        sprintf( line, "pm_xcountry_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_xcountry_test: %s: FAIL got %ld want %ld\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *arguments( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static APIRET start_child( const char *arg )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    int         n;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return 1;
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    n = strlen( me ) + 1;
    strcpy( args + n, arg );
    return DosExecPgm( NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me );
}

static HAPP start_app( const char *arg )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH];
    PROGDETAILS pd;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return NULLHANDLE;
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = PROG_PM;
    pd.pszExecutable = (PSZ)me;
    return WinStartApp( NULLHANDLE, &pd, (PSZ)arg, NULL, SAF_BACKGROUND );
}

static void env_copy( const char *name, char *out, size_t cb )
{
    PSZ value = NULL;
    out[0] = 0;
    if( DosScanEnv( (PSZ)name, (PVOID)&value ) == NO_ERROR ) strncat( out, (const char *)value, cb - 1 );
}

/* The country DosQueryCtryInfo gives now, its date format and separator. */
static LONG country_now( LONG *date_fmt, LONG *date_sep )
{
    COUNTRYCODE cc;
    COUNTRYINFO ci;
    ULONG       got = 0;
    memset( &cc, 0, sizeof( cc ) );
    memset( &ci, 0, sizeof( ci ) );
    if( DosQueryCtryInfo( sizeof( ci ), &cc, &ci, &got ) != NO_ERROR ) return -1;
    if( date_fmt ) *date_fmt = (LONG)ci.fsDateFmt;
    if( date_sep ) *date_sep = (LONG)(UCHAR)ci.szDateSeparator[0];
    return (LONG)ci.country;
}

static void finish( void )
{
    sh->stop = 1;
    step = 99;
}

static void parent_poll( void )
{
    HMODULE    hmod;
    SETCOUNTRY set_country = NULL;
    HOSTLOCALE host_locale = NULL;
    SETLOCALE  set_locale = NULL;
    char       fail[CCHMAXPATH];
    LONG       fmt = 0, sep = 0;

    switch( step ) {
    case 0:
        if( sh->child_ready != 1 ) break;
        check( "WrpSetSessionCountry in WARPINE",
               DosLoadModule( fail, sizeof( fail ), "WARPINE", &hmod ) == NO_ERROR
               && DosQueryProcAddr( hmod, 0, "WrpSetSessionCountry", (PFN *)&set_country ) == NO_ERROR, TRUE );
        if( !set_country ) { finish(); return; }
        check( "WrpQueryHostLocale names the country, code page, engine and language alone",
               DosQueryProcAddr( hmod, 0, "WrpQueryHostLocale", (PFN *)&host_locale ) == NO_ERROR && !( host_locale() & ~15UL ), TRUE );
        check( "a country of 0 is refused", set_country( 0 ), ERROR_INVALID_PARAMETER );
        check( "a country past 999 is refused", set_country( 1000 ), ERROR_INVALID_PARAMETER );
        check( "WrpSetSessionCountry(49)", set_country( GERMANY ), NO_ERROR );
        check( "  this program's DosQueryCtryInfo gives 49 at once", country_now( &fmt, &sep ), GERMANY );
        check( "  with day-month-year dates", fmt, DMY );
        check( "  and '.' between their parts", sep, '.' );
        sh->country_set = 1;
        step = 1; waited = 0;
        return;
    case 1:
        if( sh->child_country != GERMANY ) break;
        check( "the running program's DosQueryCtryInfo follows", sh->child_country, GERMANY );
        check( "  with its date format", sh->child_date_fmt, DMY );
        check( "  and its date separator", sh->child_date_sep, '.' );
        check( "a program started afterwards", start_child( "late" ), NO_ERROR );
        step = 2; waited = 0;
        return;
    case 2:
        if( sh->late_country != GERMANY ) break;
        check( "  gets the session's country from the desktop server", sh->late_country, GERMANY );
        check( "WrpSetSessionLocale, France with Japan's dates",
               DosLoadModule( fail, sizeof( fail ), "WARPINE", &hmod ) == NO_ERROR
               && DosQueryProcAddr( hmod, 0, "WrpSetSessionLocale", (PFN *)&set_locale ) == NO_ERROR
               && set_locale( "COUNTRY=FR;LANG=fr_FR;LC_TIME=ja_JP" ) == NO_ERROR, TRUE );
        step = 3; waited = 0;
        return;
    case 3:
        if( sh->mixed_country != FRANCE ) break;
        check( "  reaches the running program with all it says", sh->mixed_date_fmt, YMD );
        check( "WinStartApp", start_app( "app" ) != NULLHANDLE, TRUE );
        step = 4; waited = 0;
        return;
    case 4:
        if( !sh->app_seen ) break;
        check( "  its program has the locale of now in its environment",
               !strcmp( sh->app_lang, "fr_FR" ) && !strcmp( sh->app_time, "ja_JP" ), TRUE );
        finish();
        return;
    default:
        return;
    }
    if( ++waited > WAIT_POLLS ) {
        check( "the other program answered in time", step, -1 );
        finish();
    }
}

static void child_poll( void )
{
    LONG fmt = 0, sep = 0;
    LONG now = country_now( &fmt, &sep );
    if( role == 2 ) {
        if( now == GERMANY ) sh->late_country = now;
    } else if( now == FRANCE ) {
        sh->mixed_date_fmt = fmt;
        sh->mixed_country = now;
    } else if( sh->country_set && now == GERMANY ) {
        sh->child_date_fmt = fmt;
        sh->child_date_sep = sep;
        sh->child_country = now;
    }
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_TIMER && SHORT1FROMMP( mp1 ) == ID_POLL ) {
        if( role == 0 ) parent_poll(); else child_poll();
        if( sh->stop ) WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* The session's locale is `locale` from SAY_AFTER_MS on, for as long as the
 * test's script runs. */
#define SAY_AFTER_MS 4000
#define SAY_STAYS_MS 20000

static int say( const char *locale )
{
    APIRET (APIENTRY *set_locale)( PCSZ );
    HMODULE hmod;
    char    fail[64];
    APIRET  rc = ERROR_PROC_NOT_FOUND;

    DosSleep( SAY_AFTER_MS );
    if( DosLoadModule( fail, sizeof( fail ), "WARPINE", &hmod ) == NO_ERROR
        && DosQueryProcAddr( hmod, 0, "WrpSetSessionLocale", (PFN *)&set_locale ) == NO_ERROR ) rc = set_locale( locale );
    write_stdout( rc == NO_ERROR ? "pm_xcountry_test: said\r\n" : "pm_xcountry_test: not said\r\n" );
    DosSleep( SAY_STAYS_MS );
    return 0;
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    char  line[64];
    const char *arg = arguments();

    role = !strcmp( arg, "child" ) ? 1 : !strcmp( arg, "late" ) ? 2 : !strcmp( arg, "app" ) ? 3 : 0;
    if( role == 0 && strncmp( arg, "say ", 4 ) ) {
        if( DosAllocSharedMem( (PPVOID)&sh, SHARED_NAME, sizeof( SHARED ),
                               PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 1;
        memset( sh, 0, sizeof( SHARED ) );
    } else if( role != 0 && DosGetNamedSharedMem( (PPVOID)&sh, SHARED_NAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) {
        return 1;
    }
    if( role == 3 ) {
        env_copy( "LANG", sh->app_lang, sizeof( sh->app_lang ) );
        env_copy( "LC_TIME", sh->app_time, sizeof( sh->app_time ) );
        sh->app_seen = 1;
        return 0;
    }
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    if( !strncmp( arg, "say ", 4 ) ) return say( arg + 4 );
    WinRegisterClass( hab, "XCountry", ClientWndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "XCountry",
                                role == 0 ? "Parent" : role == 1 ? "Child" : "Late", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 40 + role * 220, 300, 200, 80, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    WinStartTimer( hab, client, ID_POLL, POLL_MS );
    if( role == 0 ) {
        if( start_child( "child" ) != NO_ERROR ) {
            check( "the child starts", 1, 0 );
            sh->stop = 1;
        }
    } else {
        sh->child_ready = role;
    }
    while( WinGetMsg( hab, &qmsg, 0, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    if( role == 0 ) {
        DosSleep( 300 );        /* the children see stop and end */
        sprintf( line, "pm_xcountry_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }
    return 0;
}
