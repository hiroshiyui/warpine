/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * main.c - wps_shell_test (ADR-0162): a program's Workplace object calls
 * carried out by the Workplace Shell process. The program links no
 * Workplace classes: its WinCreateObject, WinSetObjectData, WinOpenObject
 * and WinDestroyObject go to WPSHELL.EXE over \PIPE\WARPINE\WPS, which
 * loads Memo from WPSMEMO.DLL (registered here), makes the object, applies
 * the change, opens its Settings view and frees it; it also moves, copies
 * and shadows a file into folders there. The test that runs it
 * reads the shell's log for what the shell did.
 *
 *   wps_shell_test early   before any shell runs: a Memo only recorded
 *                          (ADR-0130), which the shell makes at its start
 *   wps_shell_test         with the shell running
 *   wps_shell_test ondemand
 *                          no shell running, but one installed in
 *                          C:\WARPINE\SHELL: WinOpenObject starts it
 *                          (ADR-0162 addendum), and it stays running
 *   wps_shell_test noserve
 *                          a broken shell installed (this program as
 *                          WPSHELL.EXE): the first WinOpenObject waits
 *                          for it and fails, the second fails at once,
 *                          and no second one is started
 *
 *   wps_shell_test pose    not the installed shell: its pipe, its folder
 *                          and the desktop window refused (ADR-0162
 *                          addendum, ADR-0190)
 *   wps_shell_test mark    marks the user profile as Shut down does ("mark
 *                          off" takes the mark away), then
 *   wps_shell_test busrecord  as the package: at most 4 session records of
 *                          all its programs together
 *   wps_shell_test buspkg  as a package (org.warpine.tests.shell, read
 *                          grant C:\DOCS): the Shell's bus services
 *                          refuse its objects and open its files only in
 *                          its data folder and grants (ADR-0167 step 3);
 *                          its NotifyEx's actions and closing come to it
 *                          alone (ADR-0171 addendum)
 *   wps_shell_test buschoose
 *                          as the package: the Shell asks the user which
 *                          program opens its file (ADR-0167 addendum
 *                          2026-12-16), the test's script choosing
 *   wps_shell_test busfile
 *                          as the package: its file dialog is the Shell's
 *                          (ADR-0211 decision 3, the file portal), the
 *                          test's script picking a file outside its
 *                          grants, which it then opens, reads and writes
 *   wps_shell_test busfilekept
 *                          as the package, a later run: the file kept for
 *                          it opens with no dialog
 *   wps_shell_test buslisten
 *                          started by buspkg: another program subscribed
 *                          to those signals, which must hear none
 *   wps_shell_test X.SHTEST
 *                          the package's program opened with its file
 *                          type (or its BIN\TOOL.EXE, the same program,
 *                          by its program object): notes OPENED.X.SHTEST
 *                          in its data folder
 *
 * Started as WPSHELL.EXE, it is that broken shell: it notes its start in
 * C:\FAKESHELL.LOG, never serves the pipe, and ends once C:\FAKESHELL.STP
 * exists (or after 60 s).
 */
#include <os2.h>
#include "wrpsvc_bus.h"
#include <stdio.h>
#include <string.h>

#define MEMO_ID       "<WRP_SHELL_MEMO>"
#define EARLY_ID      "<WRP_EARLY_MEMO>"
#define LATE_ID       "<WRP_LATE_MEMO>"
#define OPEN_SETTINGS 2

static int passed, total;

/* A file of `text`, created. */
static BOOL make_file( const char *name, const char *text )
{
    HFILE hf;
    ULONG action, written;
    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR )
        return( FALSE );
    DosWrite( hf, text, strlen( text ), &written );
    DosClose( hf );
    return( TRUE );
}

static BOOL exists( const char *name )
{
    FILESTATUS3 st;
    return( DosQueryPathInfo( name, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
}

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "%s: %s\n", ok ? "ok" : "FAIL", what );
}

#define FAKE_LOG  "C:\\FAKESHELL.LOG"
#define FAKE_STOP "C:\\FAKESHELL.STP"

/* Whether `name` ends with `tail`, without regard to case. */
static int ends_with( const char *name, const char *tail )
{
    size_t n = strlen( name ), t = strlen( tail ), i;
    if( n < t ) return( 0 );
    for( i = 0; i < t; i++ ) {
        char a = name[n - t + i], b = tail[i];
        if( a >= 'a' && a <= 'z' ) a = (char)( a - 32 );
        if( a != b ) return( 0 );
    }
    return( 1 );
}

/* The broken shell: noted, never serving, waiting for the stop file. */
static int broken_shell( void )
{
    HFILE hf;
    ULONG action, written, i;
    if( !DosOpen( FAKE_LOG, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                  OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) ) {
        DosSetFilePtr( hf, 0, FILE_END, &action );
        DosWrite( hf, "started\r\n", 9, &written );
        DosClose( hf );
    }
    for( i = 0; i < 600 && !exists( FAKE_STOP ); i++ ) DosSleep( 100 );
    return( 0 );
}

static ULONG ms_now( void )
{
    ULONG ms = 0;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof( ms ) );
    return( ms );
}

/* The shell's bus services (ADR-0166, step 4), through the proxies
 * somidl -s bus writes for wrpsvc.idl: as a program outside packages
 * ("bus"), or as the test's package ("buspkg", in its data folder). */
#define SHELL_NAME "org.warpine.Shell"
#define SHELL_PATH "/org/warpine/Shell"
#define NOTE_NAME  "org.warpine.Notifications"
#define NOTE_PATH  "/org/warpine/Notifications"
#define DATA_DIR   "C:\\WARPINE\\DATA\\org.warpine.tests.shell"
#define LISTEN_READY DATA_DIR "\\LISTEN.RDY"   /* buslisten subscribed */
#define LISTEN_STOP  DATA_DIR "\\LISTEN.STP"   /* buslisten may end */

/* Shell.CreateObject: its result code, the ID made into id (of ID_CB). */
#define ID_CB 300
static APIRET create_as( HBUS bus, const char *cls, const char *setup, const char *location, char *id, ULONG flags )
{
    string made = NULL;
    APIRET rc = org_warpine_Shell_BusCall_CreateObject( bus, SHELL_NAME, SHELL_PATH, 0, (string)cls, "Shell test shadow",
                                                         (string)setup, (string)location, flags, &made );
    id[0] = '\0';
    if( rc == NO_ERROR && made ) snprintf( id, ID_CB, "%s", made );
    if( made ) SOMFree( made );
    return( rc );
}

static APIRET create( HBUS bus, const char *cls, const char *setup, const char *location, char *id )
{
    return( create_as( bus, cls, setup, location, id, CO_REPLACEIFEXISTS ) );
}

/* ADR-0170 steps 1 and 2: the package's own objects through the Shell. */
static void object_checks( HBUS bus )
{
    char    id[ID_CB], other[ID_CB];
    boolean ok = FALSE;
    check( "a shadow of a granted file, its ID the package's own",
           create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST;OBJECTID=<MEMO>;NORENAME=YES", "<WP_DESKTOP>", id ) == NO_ERROR
           && strcmp( id, "<PKG_org.warpine.tests.shell_MEMO>" ) == 0 );
    check( "one without an ID gets one", create( bus, "WPShadow", "SHADOWID=" DATA_DIR "\\NOTE.SHTEST", "<WP_TOOLS>", other )
                                         == NO_ERROR && strncmp( other, "<PKG_org.warpine.tests.shell_", 29 ) == 0 );
    check( "a shadow of its own object", create( bus, "WPShadow", "SHADOWID=<PKG_org.warpine.tests.shell_MEMO>;OBJECTID=<TWO>",
                                                 "<WP_DESKTOP>", other ) == NO_ERROR && other[0] );
    check( "no shadow of a file outside its grants",
           create( bus, "WPShadow", "SHADOWID=C:\\OTHER\\B.SHTEST", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "nor of a program", create( bus, "WPShadow", "SHADOWID=" DATA_DIR "\\RUN.CMD", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "nor of the user's objects", create( bus, "WPShadow", "SHADOWID=<WP_DESKTOP>", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "no other class", create( bus, "WPFolder", "OBJECTID=<DIR>", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "nowhere else", create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST", "<WP_START>", other ) == ERROR_GEN_FAILURE );
    check( "no key taking the object from the user",
           create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST;NODELETE=YES", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "no other package's ID",
           create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST;OBJECTID=<PKG_org.other_X>", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "Shell.SetObjectData on its own",
           org_warpine_Shell_BusCall_SetObjectData( bus, SHELL_NAME, SHELL_PATH, 0, id, "NORENAME=YES", &ok ) == NO_ERROR && ok );
    /* A shadow's title is the granted file's name: no rename through it. */
    check( "not its shadow's title, which would rename the file",
           org_warpine_Shell_BusCall_SetObjectData( bus, SHELL_NAME, SHELL_PATH, 0, id, "TITLE=Memo of the test", &ok )
           == ERROR_GEN_FAILURE );
    /* Nor by creating it again, its title given twice. */
    check( "its shadow created again is updated",
           create_as( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST;OBJECTID=<MEMO>;TITLE=Renamed.by", "<WP_DESKTOP>", other,
                      CO_UPDATEIFEXISTS ) == NO_ERROR && strcmp( other, id ) == 0 );
    check( "but not as an object of another class",
           create_as( bus, "WPProgram", "EXENAME=test.exe;OBJECTID=<MEMO>;PARAMETERS=x", "<WP_DESKTOP>", other, CO_UPDATEIFEXISTS )
           == ERROR_GEN_FAILURE );
    {
        FILESTATUS3 st;
        check( "the granted file keeps its name", DosQueryPathInfo( "C:\\DOCS\\A.SHTEST", FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
    }
    check( "not on the user's", org_warpine_Shell_BusCall_SetObjectData( bus, SHELL_NAME, SHELL_PATH, 0, "<WP_DESKTOP>", "TITLE=Mine", &ok )
                                == ERROR_GEN_FAILURE );
    check( "Shell.DestroyObject of the user's refused",
           org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, "<WP_DESKTOP>", &ok ) == ERROR_GEN_FAILURE );
    check( "of its own done", org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    check( "and gone", org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && !ok );
    /* Opening its shadow of a file goes as OpenFile does: only with a
     * program in C:\WARPINE\APPS. */
    check( "a shadow of a granted file no program of APPS opens",
           create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\C.ZZZ;OBJECTID=<ZZZ>", "<WP_DESKTOP>", other ) == NO_ERROR && other[0] );
    check( "is not opened through it",
           org_warpine_Shell_BusCall_OpenObject( bus, SHELL_NAME, SHELL_PATH, 0, other, &ok ) == ERROR_GEN_FAILURE
           && org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, other, &ok ) == NO_ERROR && ok );
    check( "its shadow of a file of its type opens with its own program",
           org_warpine_Shell_BusCall_OpenObject( bus, SHELL_NAME, SHELL_PATH, 0, "<PKG_org.warpine.tests.shell_TWO>", &ok ) == NO_ERROR
           && ok );
    /* ADR-0170 step 2: a program object of its own program. */
    check( "a program object of its own program",
           create( bus, "WPProgram", "EXENAME=test.exe;PARAMETERS=hello;MINIMIZED=YES;HELPPANEL=12;OBJECTID=<RUN>", "<WP_TOOLS>", id )
           == NO_ERROR && strcmp( id, "<PKG_org.warpine.tests.shell_RUN>" ) == 0 );
    check( "none of another program", create( bus, "WPProgram", "EXENAME=C:\\OS2\\CMD.EXE", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "none without its program", create( bus, "WPProgram", "PARAMETERS=x", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "no STARTUPDIR", create( bus, "WPProgram", "EXENAME=TEST.EXE;STARTUPDIR=C:\\", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "no program keys on a shadow",
           create( bus, "WPShadow", "SHADOWID=C:\\DOCS\\A.SHTEST;PARAMETERS=x", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "its parameters changed",
           org_warpine_Shell_BusCall_SetObjectData( bus, SHELL_NAME, SHELL_PATH, 0, id, "PARAMETERS=again;NOAUTOCLOSE=YES", &ok ) == NO_ERROR
           && ok );
    check( "its program not", org_warpine_Shell_BusCall_SetObjectData( bus, SHELL_NAME, SHELL_PATH, 0, id, "EXENAME=TEST.EXE", &ok )
                              == ERROR_GEN_FAILURE );
    check( "and it destroyed", org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    /* ADR-0170 addendum: another of its programs, named through its .WAP;
     * opened, it notes OPENED.TOOL.SHTEST in the package's data folder. */
    check( "a program object of another of its programs",
           create( bus, "WPProgram", "EXENAME=BIN\\TOOL.EXE;PARAMETERS=TOOL.SHTEST;OBJECTID=<TOOL>", "<WP_TOOLS>", id ) == NO_ERROR
           && strcmp( id, "<PKG_org.warpine.tests.shell_TOOL>" ) == 0 );
    check( "it opens, run from inside the package",
           org_warpine_Shell_BusCall_OpenObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    check( "none of a program not in it", create( bus, "WPProgram", "EXENAME=BIN\\NONE.EXE", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "none of a file in it that is no program",
           create( bus, "WPProgram", "EXENAME=BIN\\DATA.EXE", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "none of a path out of it", create( bus, "WPProgram", "EXENAME=BIN\\..\\TEST.EXE", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    check( "that one destroyed", org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    /* Round five: an icon file of its own, by its path in the package,
     * read by the Shell through the package's file; none from outside it. */
    check( "a program object with an icon file of its own",
           create( bus, "WPProgram", "EXENAME=test.exe;ICONFILE=ART\\APP.ICO;OBJECTID=<ICONED>", "<WP_TOOLS>", id ) == NO_ERROR
           && org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    check( "none with an icon file out of it",
           create( bus, "WPProgram", "EXENAME=test.exe;ICONFILE=..\\X.ICO", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE
           && create( bus, "WPProgram", "EXENAME=test.exe;ICONFILE=ART\\NONE.ICO", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
    /* Round six: an icon resource of a module of its own, by its path in
     * the package; none of a module outside it, missing or no id. */
    check( "a program object with an icon resource of its own module",
           create( bus, "WPProgram", "EXENAME=test.exe;ICONRESOURCE=1,BIN\\TOOL.EXE;OBJECTID=<ICONRES>", "<WP_TOOLS>", id ) == NO_ERROR
           && org_warpine_Shell_BusCall_DestroyObject( bus, SHELL_NAME, SHELL_PATH, 0, id, &ok ) == NO_ERROR && ok );
    check( "none with an icon resource of a module out of it",
           create( bus, "WPProgram", "EXENAME=test.exe;ICONRESOURCE=1,..\\X.DLL", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE
           && create( bus, "WPProgram", "EXENAME=test.exe;ICONRESOURCE=1,BIN\\NONE.DLL", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE
           && create( bus, "WPProgram", "EXENAME=test.exe;ICONRESOURCE=X,BIN\\TOOL.EXE", "<WP_DESKTOP>", other ) == ERROR_GEN_FAILURE );
}

/* ADR-0170 step 3: the package's own Win*Object calls, carried out by
 * the Shell over the bus. */
static void win_object_checks( void )
{
    HOBJECT h = WinCreateObject( "WPShadow", "Through WinCreateObject", "SHADOWID=C:\\DOCS\\A.SHTEST;OBJECTID=<WIN>",
                                 "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
    check( "WinCreateObject through the Shell", h != NULLHANDLE );
    check( "WinQueryObject finds it by its ID", h && WinQueryObject( "<WIN>" ) == h );
    check( "WinSetObjectData on it", h && WinSetObjectData( h, "NOPRINT=YES" ) );
    check( "WinCreateObject of a class the Shell refuses: none, not one of its own",
           WinCreateObject( "WPFolder", "No", "OBJECTID=<NOFOLDER>", "<WP_DESKTOP>", CO_FAILIFEXISTS ) == NULLHANDLE
           && WinQueryObject( "<NOFOLDER>" ) == NULLHANDLE );
    check( "WinDestroyObject of it", h && WinDestroyObject( h ) );
    check( "and its ID names nothing", WinQueryObject( "<WIN>" ) == NULLHANDLE );
}

/* ADR-0170 addendum 2026-12-18: OS/2 1.x's program list read back in a
 * package, its objects the Shell's (QueryProgram): PrfAddProgram's object
 * through PrfQueryDefinition and among the desktop's titles. */
static void program_list_checks( void )
{
    static char details[512], titles[4096];
    PROGDETAILS  add, *d = (PROGDETAILS *)details;
    PROGTITLE   *t = (PROGTITLE *)titles;
    HPROGRAM     h;
    ULONG        need, n = 0, i, found = 0;
    memset( &add, 0, sizeof( add ) );
    add.Length = sizeof( add );
    add.progt.progc = PROG_PM;
    add.pszTitle = "Listed";
    add.pszExecutable = "test.exe";
    add.pszParameters = "listed";
    add.pszStartupDir = "C:\\";   /* left out: the Shell gives its data folder */
    h = PrfAddProgram( HINI_USERPROFILE, &add, SGH_ROOT );
    check( "PrfAddProgram on the desktop, through the Shell", h != NULLHANDLE );
    need = h ? PrfQueryDefinition( HINI_USERPROFILE, h, NULL, 0 ) : 0;
    check( "PrfQueryDefinition gives the size needed", need > sizeof( PROGDETAILS ) && need <= sizeof( details ) );
    check( "and the details, from the Shell",
           need && need <= sizeof( details ) && PrfQueryDefinition( HINI_USERPROFILE, h, d, sizeof( details ) ) == need
           && d->pszTitle && strcmp( d->pszTitle, "Listed" ) == 0 && d->pszParameters
           && strcmp( d->pszParameters, "listed" ) == 0 && d->pszExecutable && strstr( d->pszExecutable, "Shell.wap" ) );
    need = PrfQueryProgramTitles( HINI_USERPROFILE, SGH_ROOT, NULL, 0, &n );
    check( "PrfQueryProgramTitles of the desktop counts it", n >= 1 && need > 0 && need <= sizeof( titles ) );
    if( need && need <= sizeof( titles ) && PrfQueryProgramTitles( HINI_USERPROFILE, SGH_ROOT, t, sizeof( titles ), &n ) == need ) {
        for( i = 0; i < n; i++ ) found |= t[i].hprog == h && t[i].pszTitle && strcmp( t[i].pszTitle, "Listed" ) == 0;
    }
    check( "and lists its title", found );
    check( "no titles of another group", PrfQueryProgramTitles( HINI_USERPROFILE, h, NULL, 0, &n ) == 0 && n == 0 );
    check( "PrfRemoveProgram of it", h && PrfRemoveProgram( HINI_USERPROFILE, h ) );
    check( "then no details", h && PrfQueryDefinition( HINI_USERPROFILE, h, NULL, 0 ) == 0 );
}

/* ADR-0171 addendum (round seven S2): a package's notification with
 * actions, through the Shell's NotifyEx; the fake host chooses its first
 * action, then dismisses it (reason 2), and the Shell tells this
 * connection alone, as directed signals. */
static void action_checks( HBUS bus )
{
    static string pairs[] = { "open", "Open it", "later", "Later" };
    static string odd[] = { "open", "Open it", "later" };
    static string bad[] = { "op en", "Open it" };
    _IDL_SEQUENCE_string seq = { 4, 4, pairs };
    unsigned long id = 0, refused = 1, bad_key = 1, got_id = 0, closed_id = 0, reason = 0, t;
    char          key[16] = "", self[CCHMAXPATH], params[CCHMAXPATH + 16], fail[32];
    WRPBUSMESSAGE m = { .cb = sizeof( m ) };
    any           args;
    PTIB          tib;
    PPIB          pib;
    RESULTCODES   res;
    PID           pid;
    FILESTATUS3   st;
    BOOL          listening = FALSE;
    org_warpine_Notifications_BusSubscribe( bus, NOTE_NAME );
    /* Another program (one bus link a process) hears the interface too,
     * but is not the caller: this one again, "buslisten". */
    DosDelete( LISTEN_READY );
    DosDelete( LISTEN_STOP );
    DosGetInfoBlocks( &tib, &pib );
    if( DosQueryModuleName( pib->pib_hmte, sizeof( self ), self ) == NO_ERROR ) {
        size_t n = strlen( self );
        memcpy( params, self, n + 1 );
        memcpy( params + n + 1, "buslisten\0", 11 );
        if( DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, params, NULL, &res, self ) == NO_ERROR ) {
            for( t = 0; t < 100 && !listening; t++ ) {
                listening = DosQueryPathInfo( LISTEN_READY, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR;
                if( !listening ) DosSleep( 100 );
            }
        }
    }
    check( "another program of the package listens", listening );
    check( "NotifyEx with two actions: an id",
           org_warpine_Notifications_BusCall_NotifyEx( bus, NOTE_NAME, NOTE_PATH, 0, "Actions", "choose one", seq, &id ) == NO_ERROR
           && id != 0 );
    for( t = 0; t < 100 && !( got_id && closed_id ); t++ ) {
        if( WrpBusGetMessage( bus, &m, &args, 100 ) != NO_ERROR ) continue;
        if( m.ulKind == WRPBUS_SIGNAL && strcmp( m.szInterface, org_warpine_Notifications_BUS_INTERFACE ) == 0 && args._value ) {
            if( strcmp( m.szMember, "ActionInvoked" ) == 0 ) {
                org_warpine_Notifications_ActionInvoked_BusArgs *a = args._value;
                got_id = a->id;
                snprintf( key, sizeof( key ), "%s", a->key ? a->key : "" );
            } else if( strcmp( m.szMember, "Closed" ) == 0 ) {
                org_warpine_Notifications_Closed_BusArgs *c = args._value;
                closed_id = c->id;
                reason = c->reason;
            }
        }
        WrpBusFreeAny( &args );
    }
    check( "ActionInvoked with its id and the first action's key", id && got_id == id && strcmp( key, "open" ) == 0 );
    check( "then Closed with its id, dismissed (2)", id && closed_id == id && reason == 2 );
    if( listening ) {
        DosSleep( 500 );
        make_file( LISTEN_STOP, "stop" );
        listening = DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &res, &pid, res.codeTerminate ) == NO_ERROR
                    && res.codeTerminate == TC_EXIT && res.codeResult == 0;
    }
    check( "the other program heard neither", listening );
    seq._length = seq._maximum = 3;
    seq._buffer = odd;
    check( "NotifyEx of an odd list: 0",
           org_warpine_Notifications_BusCall_NotifyEx( bus, NOTE_NAME, NOTE_PATH, 0, "Odd", "x", seq, &refused ) == NO_ERROR && refused == 0 );
    seq._length = seq._maximum = 2;
    seq._buffer = bad;
    check( "NotifyEx of a key with a space: 0",
           org_warpine_Notifications_BusCall_NotifyEx( bus, NOTE_NAME, NOTE_PATH, 0, "Bad", "x", seq, &bad_key ) == NO_ERROR && bad_key == 0 );
}

/* "dies" (ADR-0223): the test stops the shell, then kills it while a call
 * through its pipe and one over the bus wait for it; later it kills the
 * bus's broker. It is told by lines of output, and answers with a line. */
static volatile ULONG over_bus_rc, over_bus_ms, taken_rc, taken_ms;
static HPIPE          taken_pipe;
static char           over_bus_error[64];
static HBUS           dying_bus;

static VOID APIENTRY call_over_bus( ULONG_PTR unused )
{
    any    args, result;
    ULONG  t = ms_now();
    APIRET rc;
    org_warpine_Shell_OpenObject_BusArgs in;
    (void)unused;
    in.id = "<WRP_NO_SUCH_OBJECT>";
    args._type = org_warpine_Shell_OpenObject_BusArgsTC();
    args._value = &in;
    rc = WrpBusCall( dying_bus, SHELL_NAME, SHELL_PATH, org_warpine_Shell_BUS_INTERFACE, "OpenObject", &args, &result, 60000,
                     over_bus_error, sizeof( over_bus_error ) );
    if( rc == NO_ERROR ) WrpBusFreeAny( &result );
    over_bus_rc = rc;
    over_bus_ms = ms_now() - t;
}

/* A request on the pipe the shell has taken already, as WinOpenObject's is
 * once the shell carries it out. */
static VOID APIENTRY call_taken( ULONG_PTR unused )
{
    static const unsigned char msg[20] = { 99 };
    ULONG answer, got, t = ms_now();
    (void)unused;
    taken_rc = DosTransactNPipe( taken_pipe, (PVOID)msg, sizeof( msg ), &answer, sizeof( answer ), &got );
    if( taken_rc == NO_ERROR && got == 0 ) taken_rc = ERROR_BROKEN_PIPE;   /* its end, read as no data */
    taken_ms = ms_now() - t;
}

static void ask_test( const char *what )
{
    char line[16];
    printf( "wps_shell_test: %s\n", what );
    fflush( stdout );
    if( !fgets( line, sizeof( line ), stdin ) ) check( "the test answers", 0 );
}

static int dies( void )
{
    HOBJECT h;
    TID     tid, tid2;
    ULONG   t, action;
    APIRET  rc;
    BOOL    opened;
    boolean ok = TRUE;
    h = WinCreateObject( "WPProgram", "Kept", "EXENAME=C:\\KEPT.EXE;OBJECTID=<WRP_KEPT_PROGRAM>", "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
    check( "dies: WinOpenObject starts the shell", h && WinOpenObject( h, OPEN_SETTINGS, FALSE ) );
    check( "dies: the shell answers over the bus", WrpBusOpen( &dying_bus ) == NO_ERROR
           && org_warpine_Shell_BusCall_OpenObject( dying_bus, SHELL_NAME, SHELL_PATH, 0, "<WRP_NO_SUCH_OBJECT>", &ok ) == NO_ERROR && !ok );
    check( "dies: its pipe opens", DosOpen( "\\PIPE\\WARPINE\\WPS", &taken_pipe, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS,
                                           OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR
           && DosSetNPHState( taken_pipe, NP_WAIT | NP_READMODE_MESSAGE ) == NO_ERROR );
    ask_test( "stop the shell" );
    DosCreateThread( &tid, call_over_bus, 0, 0, 65536 );
    DosCreateThread( &tid2, call_taken, 0, 0, 65536 );
    printf( "wps_shell_test: kill the shell in three calls\n" );
    fflush( stdout );
    t = ms_now();
    opened = WinOpenObject( h, OPEN_SETTINGS, FALSE );
    t = ms_now() - t;
    check( "dies: a call waiting for its turn starts the shell again", opened && t > 500 && t < 12000 );
    if( !opened || t <= 500 || t >= 12000 ) printf( "wps_shell_test: %lu after %lu ms\n", (ULONG)opened, t );
    DosWaitThread( &tid, DCWW_WAIT );
    DosWaitThread( &tid2, DCWW_WAIT );
    check( "dies: one the shell had taken ends with an error", taken_rc != NO_ERROR && taken_ms < 4000 );
    if( taken_rc == NO_ERROR || taken_ms >= 4000 ) printf( "wps_shell_test: %lu after %lu ms\n", taken_rc, taken_ms );
    DosClose( taken_pipe );
    check( "dies: a call over the bus ends with an error, NoReply", over_bus_rc == ERROR_GEN_FAILURE
           && strcmp( over_bus_error, "org.warpine.Error.NoReply" ) == 0 && over_bus_ms < 4000 );
    if( over_bus_rc != ERROR_GEN_FAILURE ) printf( "wps_shell_test: %lu %s after %lu ms\n", over_bus_rc, over_bus_error, over_bus_ms );
    ok = TRUE;
    check( "dies: the new shell answers over the bus",
           org_warpine_Shell_BusCall_OpenObject( dying_bus, SHELL_NAME, SHELL_PATH, 0, "<WRP_NO_SUCH_OBJECT>", &ok ) == NO_ERROR && !ok );
    ask_test( "kill the bus" );
    check( "dies: the bus is gone", WrpBusRequestName( dying_bus, "org.example.any" ) == ERROR_BROKEN_PIPE );
    ok = TRUE;
    t = ms_now();
    rc = WrpBusOpen( &dying_bus );
    if( rc == NO_ERROR ) rc = org_warpine_Shell_BusCall_OpenObject( dying_bus, SHELL_NAME, SHELL_PATH, 0, "<WRP_NO_SUCH_OBJECT>", &ok );
    t = ms_now() - t;
    check( "dies: the shell answers on a new one", rc == NO_ERROR && !ok );
    if( rc != NO_ERROR || ok ) printf( "wps_shell_test: %lu, %u after %lu ms\n", (ULONG)rc, ok, t );
    WrpBusClose( dying_bus );
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

static int bus_checks( int package )
{
    HBUS    bus;
    boolean opened = TRUE;
    any     args, result;
    char    error[64];
    org_warpine_Shell_OpenObject_BusArgs in;
    APIRET  rc;
    check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
    rc = org_warpine_Notifications_BusCall_Notify( bus, NOTE_NAME, NOTE_PATH, 0, "Shell test",
                                                   package ? "from a package" : "from a program" );
    check( "Notifications.Notify", rc == NO_ERROR );
    if( rc != NO_ERROR ) printf( "wps_shell_test: Notify gave %lu\n", rc );
    if( !package ) {
        /* Six more: the Shell shows 5 in 10 s from programs, the rest it
         * drops (ADR-0171 step 3), still answering each. */
        int i, burst = 1;
        for( i = 0; i < 6; i++ ) {
            burst &= org_warpine_Notifications_BusCall_Notify( bus, NOTE_NAME, NOTE_PATH, 0, "Burst", "one of many" ) == NO_ERROR;
        }
        check( "a burst of Notify calls answered", burst );
        check( "Shell.OpenObject of the desktop",
               org_warpine_Shell_BusCall_OpenObject( bus, SHELL_NAME, SHELL_PATH, 0, "<WP_DESKTOP>", &opened ) == NO_ERROR );
        check( "Shell.OpenObject of no object: FALSE",
               org_warpine_Shell_BusCall_OpenObject( bus, SHELL_NAME, SHELL_PATH, 0, "<WRP_NO_SUCH_OBJECT>", &opened ) == NO_ERROR
               && !opened );
        check( "Shell.OpenFile of no file: FALSE",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\NO\\SUCH.TXT", &opened ) == NO_ERROR && !opened );
        /* ADR-0199 addendum: a program outside packages records itself. */
        check( "Shell.RecordSession from a program: refused",
               org_warpine_Shell_BusCall_RecordSession( bus, SHELL_NAME, SHELL_PATH, 0, "TEST.EXE", "", "0,0,100,100,0", &opened )
               == ERROR_GEN_FAILURE );
    } else {
        action_checks( bus );
        /* By hand, to see the error's name: the arguments as the proxy
         * packs them. */
        in.id = "<WP_DESKTOP>";
        args._type = org_warpine_Shell_OpenObject_BusArgsTC();
        args._value = &in;
        error[0] = '\0';
        rc = WrpBusCall( bus, SHELL_NAME, SHELL_PATH, org_warpine_Shell_BUS_INTERFACE, "OpenObject", &args, &result, 0,
                         error, sizeof( error ) );
        TypeCode_free( args._type, NULL );
        if( rc == NO_ERROR ) WrpBusFreeAny( &result );
        check( "a package opens no object: org.warpine.Shell.Denied",
               rc == ERROR_GEN_FAILURE && strcmp( error, "org.warpine.Shell.Denied" ) == 0 );
        check( "nor a file outside its data folder and grants",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\CONFIG.SYS", &opened ) == ERROR_GEN_FAILURE );
        check( "nor one through .. out of it",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, DATA_DIR "\\..\\x.txt", &opened ) == ERROR_GEN_FAILURE );
        make_file( DATA_DIR "\\RUN.CMD", "exit" );
        check( "nor a script in it",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, DATA_DIR "\\RUN.CMD", &opened ) == ERROR_GEN_FAILURE );
        make_file( DATA_DIR "\\NOTE.SHTEST", "tea" );
        check( "a file of its own it may, opened by its program",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, DATA_DIR "\\NOTE.SHTEST", &opened ) == NO_ERROR
               && opened );
        /* ADR-0167 step 3: its read grant C:\DOCS, which the test filled. */
        check( "a file under its read grant",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\A.SHTEST", &opened ) == NO_ERROR
               && opened );
        /* ADR-0167 addendum: a choice among the programs in APPS that
         * open it (this package and the test's second, in either order),
         * as "Open as" offers; the second notes OPENED.D.SHTEST in its own
         * data folder. */
        {
            _IDL_SEQUENCE_string ids = { 0, 0, NULL };
            ULONG                i;
            int                  first = 0, second = 0;
            check( "the programs that may open a file of its type",
                   org_warpine_Shell_BusCall_QueryOpeners( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\D.SHTEST", &ids ) == NO_ERROR
                   && ids._length == 2 );
            for( i = 0; i < ids._length; i++ ) {
                if( strcmp( ids._buffer[i], "<WARPINE_WAP_org.warpine.tests.shell>" ) == 0 ) first = 1;
                if( strcmp( ids._buffer[i], "<WARPINE_WAP_org.warpine.tests.shell2>" ) == 0 ) second = 1;
                SOMFree( ids._buffer[i] );
            }
            if( ids._buffer ) SOMFree( ids._buffer );
            check( "both packages of its type", first && second );
        }
        check( "opened with the one it chose",
               org_warpine_Shell_BusCall_OpenFileWith( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\D.SHTEST",
                                                       "<WARPINE_WAP_org.warpine.tests.shell2>", &opened ) == NO_ERROR && opened );
        check( "not with an object that does not open it",
               org_warpine_Shell_BusCall_OpenFileWith( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\D.SHTEST", "<WP_DESKTOP>", &opened )
               == ERROR_GEN_FAILURE );
        {
            _IDL_SEQUENCE_string none = { 0, 0, NULL };
            check( "no openers of a file outside its grants",
                   org_warpine_Shell_BusCall_QueryOpeners( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\OTHER\\B.SHTEST", &none )
                   == ERROR_GEN_FAILURE );
        }
        check( "not one beside it",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\OTHER\\B.SHTEST", &opened ) == ERROR_GEN_FAILURE );
        check( "nor one through a host link out of it",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\LINK\\B.SHTEST", &opened )
               == ERROR_GEN_FAILURE );
        check( "nor one no program in C:\\WARPINE\\APPS opens",
               org_warpine_Shell_BusCall_OpenFile( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\C.ZZZ", &opened ) == ERROR_GEN_FAILURE );
        /* ADR-0199 addendum: its own program, but no Shut down recording;
         * a program not its own refused. */
        opened = TRUE;
        check( "RecordSession with no Shut down: FALSE",
               org_warpine_Shell_BusCall_RecordSession( bus, SHELL_NAME, SHELL_PATH, 0, "TEST.EXE", "x", "0,0,100,100,0", &opened )
               == NO_ERROR && !opened );
        check( "RecordSession of a program not its own: refused",
               org_warpine_Shell_BusCall_RecordSession( bus, SHELL_NAME, SHELL_PATH, 0, "..\\OTHER.EXE", "", "0,0,100,100,0", &opened )
               == ERROR_GEN_FAILURE );
        object_checks( bus );
        win_object_checks();
        program_list_checks();
    }
    WrpBusClose( bus );
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* As the test's package, while the profile is marked as at Shut down: its
 * programs' records counted together (code review 2026-12-17: each of its
 * programs had a count of its own, so one package took every place). */
static int record_checks( void )
{
    static const struct { const char *program, *params; int taken; } records[] = {
        { "TEST.EXE", "1", 1 }, { "BIN\\TOOL.EXE", "2", 1 }, { "TEST.EXE", "3", 1 }, { "BIN\\TOOL.EXE", "4", 1 },
        { "BIN\\TOOL.EXE", "5", 0 }, { "TEST.EXE", "6", 0 }, { "TEST.EXE", "1", 1 },
    };
    HBUS bus = 0;
    size_t  i;
    boolean taken;
    char    what[64];
    if( WrpBusOpen( &bus ) != NO_ERROR ) { printf( "wps_shell_test: no bus\n" ); return( 1 ); }
    for( i = 0; i < sizeof( records ) / sizeof( records[0] ); i++ ) {
        taken = !records[i].taken;
        snprintf( what, sizeof( what ), "RecordSession %s %s: %s", records[i].program, records[i].params,
                  records[i].taken ? "recorded" : "no place left" );
        check( what, org_warpine_Shell_BusCall_RecordSession( bus, SHELL_NAME, SHELL_PATH, 0, (string)records[i].program,
                                                              (string)records[i].params, "0,0,100,100,0", &taken ) == NO_ERROR
                     && !taken == !records[i].taken );
    }
    WrpBusClose( bus );
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

int main( int argc, char **argv )
{
    HOBJECT h;
    if( ends_with( argv[0], "WPSHELL.EXE" ) ) return( broken_shell() );
    /* The package's program, started by the Shell with a file of its type
     * (ADR-0167 step 3): it notes the file in its data folder and ends. */
    if( argc > 1 && ends_with( argv[1], ".SHTEST" ) ) {
        char note[CCHMAXPATH + 8];
        snprintf( note, sizeof( note ), "OPENED.%s", strrchr( argv[1], '\\' ) ? strrchr( argv[1], '\\' ) + 1 : argv[1] );
        make_file( note, argv[1] );
        return( 0 );
    }
    /* ADR-0162 addendum: a program that is not the installed shell may
     * not serve the shell's pipe, nor change the shell's folder, nor name
     * the desktop window (ADR-0190). */
    if( argc > 1 && strcmp( argv[1], "pose" ) == 0 ) {
        HPIPE  hp;
        HFILE  hf;
        ULONG  action;
        APIRET rc = DosCreateNPipe( "\\PIPE\\WARPINE\\WPS", &hp, NP_ACCESS_DUPLEX, NP_WAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1,
                                    4096, 4096, 0 );
        if( rc == NO_ERROR ) DosClose( hp );
        check( "pose: the shell's pipe refused to another program", rc == ERROR_ACCESS_DENIED );
        rc = DosOpen( "C:\\WARPINE\\SHELL\\WPSHELL.EXE", &hf, &action, 0, FILE_NORMAL,
                      OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
        if( rc == NO_ERROR ) DosClose( hf );
        check( "pose: the shell's folder kept from the program", rc == ERROR_ACCESS_DENIED );
        check( "pose: nor made by it", DosCreateDir( "C:\\warpine\\shell\\sub", NULL ) == ERROR_ACCESS_DENIED );
        check( "pose: the desktop window is the shell's to name", WrpSetDesktopWindow( NULLHANDLE ) == ERROR_ACCESS_DENIED );
        check( "pose: so are the Task Bar's buttons", WrpSetTaskbarButtonRect( 1, NULL ) == ERROR_ACCESS_DENIED );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* Any program but the shell asking it to stop (OP_QUIT, op 5, as
     * WPSHELL /Q sends it): refused, the shell serves on (ADR-0162
     * addendum 2026-12-11). */
    if( argc > 1 && strcmp( argv[1], "quit" ) == 0 ) {
        unsigned char msg[20] = { 5 };
        ULONG         answer = 99, got = 0;
        APIRET        rc = DosCallNPipe( "\\PIPE\\WARPINE\\WPS", msg, sizeof( msg ), &answer, sizeof( answer ), &got, 5000 );
        check( "quit: the shell answers another program", rc == NO_ERROR && got == 4 );
        check( "quit: and refuses to stop for it", answer == 0 );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* Junk on the shell's pipe (ADR-0191 rule 7): a request too short, one
     * whose string runs past its end, an unknown operation, one larger
     * than the shell's buffer, and an empty one. Each is answered 0 (the
     * malformed ones refused by the shell's parser, the unknown operation
     * by its dispatcher doing nothing), and the shell serves on. */
    if( argc > 1 && strcmp( argv[1], "junk" ) == 0 ) {
        static unsigned char big[40000];
        static const unsigned char short_req[5] = { 1 };
        /* OP_CREATE, then a string of 200 bytes with none of them there. */
        static const unsigned char past_end[14] = { 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 0 };
        /* Operation 99 with its four strings, all empty. */
        static const unsigned char unknown_op[20] = { 99 };
        static const struct { const char *what; const unsigned char *msg; ULONG len; } junk[] = {
            { "a request too short", short_req, sizeof( short_req ) },
            { "a string past the request's end", past_end, sizeof( past_end ) },
            { "an unknown operation", unknown_op, sizeof( unknown_op ) },
        };
        unsigned char quit[20] = { 5 };
        ULONG         answer, got, k;
        APIRET        rc;
        for( k = 0; k < sizeof( junk ) / sizeof( junk[0] ); k++ ) {
            char name[96];
            answer = 99;
            got = 0;
            rc = DosCallNPipe( "\\PIPE\\WARPINE\\WPS", (PVOID)junk[k].msg, junk[k].len, &answer, sizeof( answer ), &got, 5000 );
            snprintf( name, sizeof( name ), "junk: %s answered 0", junk[k].what );
            check( name, rc == NO_ERROR && got == 4 && answer == 0 );
        }
        big[0] = 1;
        answer = 99;
        got = 0;
        /* Past the shell's buffer: its read answers ERROR_MORE_DATA, it
         * answers 0 and reads the rest before disconnecting (CI
         * 2026-12-12: it stopped at the first ERROR_MORE_DATA of the
         * rest, disconnected, and the answer was sometimes thrown away). */
        rc = DosCallNPipe( "\\PIPE\\WARPINE\\WPS", big, sizeof( big ), &answer, sizeof( answer ), &got, 5000 );
        check( "junk: a request past the shell's buffer answered 0", rc == NO_ERROR && got == 4 && answer == 0 );
        answer = 99;
        got = 0;
        rc = DosCallNPipe( "\\PIPE\\WARPINE\\WPS", big, 0, &answer, sizeof( answer ), &got, 5000 );
        check( "junk: an empty request answered 0", rc == NO_ERROR && got == 4 && answer == 0 );
        answer = 99;
        got = 0;
        rc = DosCallNPipe( "\\PIPE\\WARPINE\\WPS", quit, sizeof( quit ), &answer, sizeof( answer ), &got, 5000 );
        check( "junk: the shell serves on", rc == NO_ERROR && got == 4 && answer == 0 );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[1], "bus" ) == 0 ) return( bus_checks( 0 ) );
    if( argc > 1 && strcmp( argv[1], "buspkg" ) == 0 ) return( bus_checks( 1 ) );
    if( argc > 1 && strcmp( argv[1], "busrecord" ) == 0 ) return( record_checks() );
    /* As Shut down marks the user profile, and the mark taken away. */
    if( argc > 1 && strcmp( argv[1], "mark" ) == 0 )
        return( PrfWriteProfileString( HINI_USERPROFILE, "WrpWPS:Session", "Recording", argc > 2 ? NULL : "1" ) ? 0 : 1 );
    /* As the package (ADR-0211 decision 3): a file outside its grants,
     * picked in the Shell's file dialog by the test's script, is then its
     * to open; and in a later run, when the user kept it. */
    if( argc > 1 && ( strcmp( argv[1], "busfile" ) == 0 || strcmp( argv[1], "busfilekept" ) == 0 ) ) {
        static const char file[] = "C:\\OTHER\\B.SHTEST";
        const ULONG       mode = OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE;
        HFILE             hf = 0, second = 0;
        ULONG             action = 0, n = 0, at = 0;
        char              text[8] = "";
        APIRET            rc;
        if( argv[1][7] == 0 ) {
            FILEDLG fd;
            HAB     hab = WinInitialize( 0 );
            HMQ     hmq = WinCreateMsgQueue( hab, 0 );
            rc = DosOpen( file, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, mode, NULL );
            check( "before the dialog the file is not the package's", rc != NO_ERROR );
            check( "nor a file beside it", DosOpen( "C:\\OTHER\\B.TXT", &hf, &action, 0, FILE_NORMAL,
                                                    OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, mode, NULL ) != NO_ERROR );
            memset( &fd, 0, sizeof( fd ) );
            fd.cbSize = sizeof( fd );
            fd.fl = FDS_OPEN_DIALOG | FDS_CENTER;
            fd.pszTitle = "Pick a file";
            strcpy( fd.szFullFile, file );
            check( "the Shell's dialog gives the file the user picked",
                   WinFileDlg( HWND_DESKTOP, HWND_DESKTOP, &fd ) && fd.lReturn == DID_OK && stricmp( fd.szFullFile, file ) == 0 );
            /* Recording a grant is the installed Shell's alone. */
            check( "the package grants itself nothing",
                   WrpGrantFile( "org.warpine.tests.shell", "C:\\OTHER\\B.TXT", WRP_GRANT_KEEP ) == ERROR_ACCESS_DENIED );
            WinDestroyMsgQueue( hmq );
            WinTerminate( hab );
        }
        rc = DosOpen( file, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, mode, NULL );
        check( "the file opens, to write too", rc == NO_ERROR );
        check( "and is read", DosRead( hf, text, 1, &n ) == NO_ERROR && n == 1 && text[0] == 'x' );
        check( "and written", DosWrite( hf, "+", 1, &n ) == NO_ERROR && n == 1 );
        /* A second open is a file of its own, at its own place. */
        rc = DosOpen( file, &second, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, mode, NULL );
        check( "a second open has its own position",
               rc == NO_ERROR && DosSetFilePtr( second, 0, FILE_CURRENT, &at ) == NO_ERROR && at == 0
               && DosRead( second, text, 2, &n ) == NO_ERROR && n == 2 && text[1] == '+' );
        DosClose( second );
        DosClose( hf );
        check( "the file beside it stays out of reach", DosOpen( "C:\\OTHER\\B.TXT", &hf, &action, 0, FILE_NORMAL,
                                                                 OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, mode, NULL ) != NO_ERROR );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* As the package (ADR-0167 addendum 2026-12-16): the Shell asks the
     * user which program opens its file; the test's script answers. */
    if( argc > 1 && strcmp( argv[1], "buschoose" ) == 0 ) {
        HBUS    bus;
        boolean shown = FALSE;
        check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
        check( "ChooseOpener of a file of its type: shown",
               org_warpine_Shell_BusCall_ChooseOpener( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\DOCS\\D.SHTEST", &shown ) == NO_ERROR
               && shown );
        check( "not of a file outside its grants",
               org_warpine_Shell_BusCall_ChooseOpener( bus, SHELL_NAME, SHELL_PATH, 0, "C:\\OTHER\\B.SHTEST", &shown )
               == ERROR_GEN_FAILURE );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* As the package, its notification with actions alone, shown in the
     * Shell's own window (WARPINE_NOTIFICATIONS=desktop), whose first
     * button the test's script presses (round eight S6). */
    if( argc > 1 && strcmp( argv[1], "busaction" ) == 0 ) {
        HBUS bus;
        check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
        action_checks( bus );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* Its notification closed by the window's close box: dismissed (2),
     * no action, and the Shell still serving (round eight S6). */
    if( argc > 1 && strcmp( argv[1], "busclose" ) == 0 ) {
        static string        pairs[] = { "open", "Open it" };
        _IDL_SEQUENCE_string seq = { 2, 2, pairs };
        HBUS                 bus;
        WRPBUSMESSAGE        m = { .cb = sizeof( m ) };
        any                  args;
        unsigned long        id = 0, closed_id = 0, reason = 0, acted = 0, t;
        check( "the bus opens", WrpBusOpen( &bus ) == NO_ERROR );
        org_warpine_Notifications_BusSubscribe( bus, NOTE_NAME );
        check( "NotifyEx: an id", org_warpine_Notifications_BusCall_NotifyEx( bus, NOTE_NAME, NOTE_PATH, 0, "Close me", "x", seq, &id )
                                  == NO_ERROR && id != 0 );
        for( t = 0; t < 300 && !closed_id; t++ ) {
            if( WrpBusGetMessage( bus, &m, &args, 100 ) != NO_ERROR ) continue;
            if( m.ulKind == WRPBUS_SIGNAL && strcmp( m.szInterface, org_warpine_Notifications_BUS_INTERFACE ) == 0 && args._value ) {
                if( strcmp( m.szMember, "ActionInvoked" ) == 0 ) acted++;
                if( strcmp( m.szMember, "Closed" ) == 0 ) {
                    org_warpine_Notifications_Closed_BusArgs *c = args._value;
                    closed_id = c->id;
                    reason = c->reason;
                }
            }
            WrpBusFreeAny( &args );
        }
        check( "closed by its close box: dismissed (2), no action", closed_id == id && reason == 2 && !acted );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* Started by buspkg's action_checks: subscribed to the Shell's
     * notification signals, it must hear none of those meant for its
     * starter (ADR-0171 addendum); 0 when it heard none. */
    if( argc > 1 && strcmp( argv[1], "buslisten" ) == 0 ) {
        HBUS        b;
        WRPBUSMESSAGE m = { .cb = sizeof( m ) };
        any         a;
        FILESTATUS3 st;
        ULONG       t;
        int         heard = 0;
        if( WrpBusOpen( &b ) != NO_ERROR || org_warpine_Notifications_BusSubscribe( b, NOTE_NAME ) != NO_ERROR ) return( 2 );
        make_file( LISTEN_READY, "ready" );
        for( t = 0; t < 100; t++ ) {
            if( WrpBusGetMessage( b, &m, &a, 100 ) == NO_ERROR ) {
                if( m.ulKind == WRPBUS_SIGNAL && strcmp( m.szInterface, org_warpine_Notifications_BUS_INTERFACE ) == 0 ) heard++;
                WrpBusFreeAny( &a );
            }
            if( DosQueryPathInfo( LISTEN_STOP, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR ) break;
        }
        return( heard ? 1 : 0 );
    }
    if( argc > 1 && strcmp( argv[1], "dies" ) == 0 ) return( dies() );
    check( "WinRegisterObjectClass", WinRegisterObjectClass( "Memo", "WPSMEMO" ) );
    if( argc > 1 && strcmp( argv[1], "noserve" ) == 0 ) {
        ULONG t;
        h = WinCreateObject( "Memo", "Lost", "TEXT=lost", "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
        t = ms_now();
        check( "WinOpenObject: a shell that never serves, waited for, then FALSE", h && !WinOpenObject( h, OPEN_SETTINGS, FALSE ) );
        check( "... after waiting for it", ms_now() - t >= 10000 );
        t = ms_now();
        check( "WinOpenObject again: FALSE at once, no other shell started", !WinOpenObject( h, OPEN_SETTINGS, FALSE )
               && ms_now() - t < 3000 );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[1], "early" ) == 0 ) {
        check( "WinCreateObject without a shell: recorded",
               WinCreateObject( "Memo", "Early", "TEXT=early;OBJECTID=" EARLY_ID, "<WP_DESKTOP>", CO_REPLACEIFEXISTS ) != NULLHANDLE );
        check( "WinOpenObject without a shell fails", !WinOpenObject( WinQueryObject( EARLY_ID ), OPEN_SETTINGS, FALSE ) );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[1], "ondemand" ) == 0 ) {
        h = WinCreateObject( "Memo", "Late", "TEXT=late;OBJECTID=" LATE_ID, "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
        check( "WinCreateObject without a shell: recorded", h != NULLHANDLE );
        check( "WinOpenObject starts the shell, which opens the view", WinOpenObject( h, OPEN_SETTINGS, FALSE ) );
        check( "WinDestroyObject through the shell it started", WinDestroyObject( h ) && WinQueryObject( LATE_ID ) == NULLHANDLE );
        printf( "wps_shell_test: done %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    h = WinCreateObject( "Memo", "Draft", "TEXT=tea;OBJECTID=" MEMO_ID, "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
    check( "WinCreateObject through the shell", h != NULLHANDLE && WinQueryObject( MEMO_ID ) == h );
    check( "WinSetObjectData through the shell", WinSetObjectData( h, "TEXT=coffee" ) );
    check( "WinOpenObject: the shell opens the Settings view", WinOpenObject( h, OPEN_SETTINGS, FALSE ) );
    check( "WinDestroyObject through the shell", WinDestroyObject( h ) && WinQueryObject( MEMO_ID ) == NULLHANDLE );
    check( "WinOpenObject: no object", !WinOpenObject( h, OPEN_SETTINGS, FALSE ) );
    /* The installed applications' program objects, in Productivity
     * (the test installs a TEXTEDIT before the shell starts). */
    {
        HOBJECT app = WinQueryObject( "<WARPINE_APP_TEXTEDIT>" ), in = NULLHANDLE;
        ULONG   cb = sizeof( in );
        char    key[9];
        sprintf( key, "%08lX", (unsigned long)app );
        check( "the shell gave the installed Text Editor a program object", app != NULLHANDLE );
        check( "... in a folder (Productivity)", app && PrfQueryProfileData( HINI_USERPROFILE, "WrpWPS:Locations", key, &in, &cb )
               && cb == sizeof( in ) && in != NULLHANDLE );
    }
    /* A package dropped into C:\WARPINE\APPS (ADR-0165, step 5): its
     * program object, by the ID its manifest gives (the test packs one). */
    {
        HOBJECT pkg = WinQueryObject( "<WARPINE_WAP_org.warpine.tests.shell>" ), in = NULLHANDLE;
        ULONG   cb = sizeof( in );
        char    key[9];
        sprintf( key, "%08lX", (unsigned long)pkg );
        check( "the shell gave the package in APPS a program object", pkg != NULLHANDLE );
        check( "... in a folder too", pkg && PrfQueryProfileData( HINI_USERPROFILE, "WrpWPS:Locations", key, &in, &cb )
               && cb == sizeof( in ) && in != NULLHANDLE );
    }
    /* A file moved, copied and shadowed into folders by the shell. */
    {
        HOBJECT file, a, b, moved, copy, shadow;
        DosCreateDir( "C:\\WPSPLACE", NULL );
        DosCreateDir( "C:\\WPSPLACE\\A", NULL );
        DosCreateDir( "C:\\WPSPLACE\\B", NULL );
        make_file( "C:\\WPSPLACE\\A\\note.txt", "tea" );
        file = WinQueryObject( "C:\\WPSPLACE\\A\\note.txt" );
        a = WinQueryObject( "C:\\WPSPLACE\\A" );
        b = WinQueryObject( "C:\\WPSPLACE\\B" );
        check( "WinMoveObject: not into an object that is no folder", WinMoveObject( file, file, 0 ) == NULLHANDLE );
        moved = WinMoveObject( file, b, 0 );
        check( "WinMoveObject through the shell: the file moved, its handle its new path's",
               moved != NULLHANDLE && exists( "C:\\WPSPLACE\\B\\note.txt" ) && !exists( "C:\\WPSPLACE\\A\\note.txt" )
               && WinQueryObject( "C:\\WPSPLACE\\B\\note.txt" ) == moved );
        copy = WinCopyObject( moved, a, 0 );
        check( "WinCopyObject through the shell: a copy in the folder",
               copy != NULLHANDLE && copy != moved && exists( "C:\\WPSPLACE\\A\\note.txt" ) && exists( "C:\\WPSPLACE\\B\\note.txt" ) );
        shadow = WinCreateShadow( moved, a, 0 );
        check( "WinCreateShadow through the shell: a shadow's handle", shadow != NULLHANDLE && shadow != moved && shadow != copy );
        check( "WinDestroyObject: the shadow, the file kept", WinDestroyObject( shadow ) && exists( "C:\\WPSPLACE\\B\\note.txt" ) );
    }
    /* WinSaveObject (round seven K7): the shell saves an object it holds,
     * at once and deferred; a destroyed one is not saved. */
    {
        HOBJECT early = WinQueryObject( EARLY_ID );
        check( "WinSaveObject through the shell: now and soon", early && WinSaveObject( early, FALSE ) && WinSaveObject( early, TRUE ) );
        check( "WinDestroyObject: the object recorded before the shell started",
               WinDestroyObject( early ) && WinQueryObject( EARLY_ID ) == NULLHANDLE );
        check( "WinSaveObject: a destroyed object not", !WinSaveObject( early, FALSE ) );
    }
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
