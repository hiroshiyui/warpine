/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wap_hello.c - the program of a Warpine Application Package (ADR-0165):
 * `make package` puts it, WAPGREET.DLL (in LIB/) and pkg/WAP.TOML into
 * wap_hello.wap with `wap build`. Run on its own, with the DLL beside it,
 * it checks the DLL answers. Run from its package with the argument
 * `package` (`warpine wap_hello.wap package`), it also checks it runs in
 * place (step 2b): the program and its DLL are named by their paths in the
 * package's folder, its files read there, and the folder refuses changes;
 * that it starts in its data folder (step 4), where it keeps a file; and
 * that it starts programs of its package by their paths there: BIN/OTHER.EXE
 * (a copy of itself) and itself, each run as `child NAME`, ending with 0
 * when its module name is NAME; and that Warpine's C:\OS2 reads but
 * refuses its changes, those of CMD.EXE (built in, in its process) and
 * those of C:\TOOLS\WAP_HELLO.EXE, a program outside the package the
 * test puts on drive C, run as `write PATH` (ADR-0165 addendum); and that
 * its messages reach that program's window, run as `listen`, only when
 * they are DDE's (ADR-0165 addendum). With `package enforced` (a kernel with
 * Landlock), it also checks its manifest's permissions hold (step 6): it
 * reads drive C, writes nowhere but its data folder, and has no network.
 */
#include <os2.h>
#include <os2/warpine.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>

const char *WapGreet( void );
ULONG WapAdd( ULONG a, ULONG b );

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "wap_hello: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

/* Where `wap_hello.wap` is mounted, and its data folder. */
#define FOLDER "C:\\WARPINE\\PACKAGES\\org.warpine.samples.hello"
#define DATA   "WARPINE\\DATA\\org.warpine.samples.hello"

/* Its data folder is the current directory, and keeps a file written by a
 * relative name. */
static void check_data_folder( void )
{
    ULONG disk, map, len;
    HFILE file;
    ULONG action, got;
    char dir[ 260 ], text[ 16 ];
    static const char note[] = "kept";

    len = sizeof( dir );
    check( "it starts on drive C", DosQueryCurrentDisk( &disk, &map ) == NO_ERROR && disk == 3 );
    check( "in its data folder", DosQueryCurrentDir( 0, ( PBYTE )dir, &len ) == NO_ERROR && strcmp( dir, DATA ) == 0 );
    check( "which keeps a file",
           DosOpen( "NOTE.TXT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                    OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR
           && DosWrite( file, note, sizeof( note ) - 1, &got ) == NO_ERROR && got == sizeof( note ) - 1
           && DosClose( file ) == NO_ERROR
           && DosOpen( "C:\\" DATA "\\NOTE.TXT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                       OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR
           && DosRead( file, text, sizeof( text ), &got ) == NO_ERROR && got == 4 && memcmp( text, note, 4 ) == 0
           && DosClose( file ) == NO_ERROR );
}

/* Whether `path` names a file or folder. */
static int exists( const char *path )
{
    FILESTATUS3 st;
    return DosQueryPathInfo( path, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR;
}

/* Run `command` in CMD.EXE (`/C`), waiting for it. */
static APIRET run_cmd( const char *command )
{
    char args[ 300 ], failed[ 64 ];
    RESULTCODES result;
    ULONG len = strlen( command );

    if( len + 13 > sizeof( args ) ) return ERROR_INVALID_PARAMETER;
    strcpy( args, "CMD.EXE" );
    strcpy( args + 8, "/C " );
    strcpy( args + 11, command );
    args[ len + 12 ] = '\0';
    return DosExecPgm( failed, sizeof( failed ), EXEC_SYNC, args, NULL, &result, "CMD.EXE" );
}

/* Start C:\TOOLS\WAP_HELLO.EXE (outside the package) as `write <path>`:
   its result code, DosOpen's for `path`. */
static ULONG start_writer( const char *path )
{
    static const char tool[] = "C:\\TOOLS\\WAP_HELLO.EXE";
    char args[ 300 ], failed[ 64 ];
    RESULTCODES result;
    ULONG len = strlen( path );

    if( sizeof( tool ) + len + 8 > sizeof( args ) ) return 99;
    strcpy( args, tool );
    strcpy( args + sizeof( tool ), "write " );
    strcpy( args + sizeof( tool ) + 6, path );
    args[ sizeof( tool ) + 7 + len ] = '\0';
    if( DosExecPgm( failed, sizeof( failed ), EXEC_SYNC, args, NULL, &result, tool ) != NO_ERROR ) return 98;
    return result.codeResult;
}

/* Warpine's C:\OS2 (its profiles, kept writable for Warpine) is read but
   not changed by the package's program, nor by a program it starts. */
static void check_warpine_folder( void );
static void check_messages( void );

static void check_system_folder( void )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        found = 1, action;
    HFILE        file;
    APIRET       rc;

    rc = DosFindFirst( "C:\\OS2\\*", &dir, FILE_DIRECTORY, &ff, sizeof( ff ), &found, FIL_STANDARD );
    check( "Warpine's C:\\OS2 lists", rc == NO_ERROR );
    if( rc == NO_ERROR ) DosFindClose( dir );
    rc = DosOpen( "C:\\OS2\\PLANTED.DLL", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                  OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    check( "but refuses a new file", rc == ERROR_ACCESS_DENIED );
    check( "and a new folder", DosCreateDir( "c:\\os2\\new", NULL ) == ERROR_ACCESS_DENIED );
    check( "a CMD.EXE it starts writes in its data folder",
           run_cmd( "echo child> CHILD.TXT" ) == NO_ERROR && exists( "CHILD.TXT" ) );
    run_cmd( "echo child> C:\\OS2\\CHILD.TXT" );
    check( "but not in C:\\OS2", !exists( "C:\\OS2\\CHILD.TXT" ) );
    check( "a program outside the package it starts writes in its data folder",
           start_writer( "CHILD2.TXT" ) == NO_ERROR && exists( "CHILD2.TXT" ) );
    check( "but not in C:\\OS2", start_writer( "C:\\OS2\\CHILD2.TXT" ) == ERROR_ACCESS_DENIED );
    check_warpine_folder();
}

/* What else a package is kept from (ADR-0165 addenda, 2026-12-06):
 * C:\WARPINE but its data folder, other packages' data (the test plants
 * C:\WARPINE\DATA\org.warpine.tests.other\SECRET.TXT), Warpine's
 * profiles and the session's choice of user profile, Warpine's pipes. */
static void check_warpine_folder( void )
{
    ULONG      action;
    HFILE      file;
    APIRET     rc;
    PRFPROFILE prf;
    char       user[] = "C:\\HOME.INI", sys[] = "C:\\OS2\\OS2SYS.INI";

    rc = DosOpen( "C:\\WARPINE\\PLANTED.EXE", &file, &action, 0, FILE_NORMAL,
                  OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    check( "C:\\WARPINE refuses a new file", rc == ERROR_ACCESS_DENIED );
    rc = DosOpen( "C:\\WARPINE\\DATA\\org.warpine.tests.other\\SECRET.TXT", &file, &action, 0, FILE_NORMAL,
                  OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    check( "another package's data is not even read", rc == ERROR_ACCESS_DENIED );
    check( "its user profile is its own, in its data folder",
           PrfWriteProfileString( HINI_USERPROFILE, "WapHello", "Key", "v" ) && exists( "OS2.INI" ) );
    check( "Warpine's system profile is not written", !PrfWriteProfileString( HINI_SYSTEMPROFILE, "WapHello", "Key", "v" ) );
    prf.cchUserName = sizeof( user );
    prf.pszUserName = user;
    prf.cchSysName = sizeof( sys );
    prf.pszSysName = sys;
    check( "nor the session's user profile chosen", !PrfReset( 0, &prf ) && !exists( "C:\\HOME.INI" ) );
    rc = DosOpen( "\\PIPE\\WARPINE\\WPS", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                  OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    check( "and the Workplace Shell's pipe is closed to it", rc == ERROR_ACCESS_DENIED );
    check( "the user's input methods are not its to change", WrpApplyInputMethods() == ERROR_ACCESS_DENIED );
    check( "nor what an engine learned its to delete", WrpClearEngineData( "org.warpine.samples.hello" ) == ERROR_ACCESS_DENIED );
}

/* Start `program` of the package as `child <program>`: its result code. */
static ULONG start_child( const char *program )
{
    char args[ 300 ], failed[ 64 ];
    RESULTCODES result;
    ULONG len = strlen( program );

    if( len + 8 > sizeof( args ) ) return 99;
    strcpy( args, program );
    strcpy( args + len + 1, "child " );
    strcpy( args + len + 7, program );
    args[ 2 * len + 8 ] = '\0';
    if( DosExecPgm( failed, sizeof( failed ), EXEC_SYNC, args, NULL, &result, program ) != NO_ERROR ) return 98;
    return result.codeResult;
}

static void check_package( const char *argv0 )
{
    PTIB tib;
    PPIB pib;
    HMODULE dll;
    HFILE file;
    ULONG action, got;
    char name[ 260 ], text[ 512 ];

    DosGetInfoBlocks( &tib, &pib );
    check( "its command line names it there", strcmp( argv0, FOLDER "\\WAP_HELLO.EXE" ) == 0 );
    check( "the program is in the package's folder",
           DosQueryModuleName( pib->pib_hmte, sizeof( name ), name ) == NO_ERROR
           && strcmp( name, FOLDER "\\WAP_HELLO.EXE" ) == 0 );
    check( "its DLL came from the package's LIB folder",
           DosQueryModuleHandle( "WAPGREET", &dll ) == NO_ERROR
           && DosQueryModuleName( dll, sizeof( name ), name ) == NO_ERROR
           && strcmp( name, FOLDER "\\LIB\\WAPGREET.DLL" ) == 0 );
    check( "the package's manifest reads",
           DosOpen( FOLDER "\\WAP.TOML", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                    OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR
           && DosRead( file, text, sizeof( text ) - 1, &got ) == NO_ERROR
           && ( text[ got ] = '\0', strstr( text, "id = \"org.warpine.samples.hello\"" ) != NULL )
           && DosClose( file ) == NO_ERROR );
    check( "the package's folder refuses a new file",
           DosOpen( FOLDER "\\NEW.TXT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS,
                    OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) == ERROR_WRITE_PROTECT );
    check( "and deleting its program", DosDelete( FOLDER "\\WAP_HELLO.EXE" ) == ERROR_WRITE_PROTECT );
    check_data_folder();
    {
        ULONG type = 0;
        check( "its other program's type is known",
               DosQueryAppType( FOLDER "\\BIN\\OTHER.EXE", &type ) == NO_ERROR && type != 0 );
    }
    check( "it starts its other program from the package", start_child( FOLDER "\\BIN\\OTHER.EXE" ) == 0 );
    check( "and a copy of itself", start_child( FOLDER "\\WAP_HELLO.EXE" ) == 0 );
    check_system_folder();
    check_messages();
}

/* ---- Messages to another program's window (ADR-0165 addendum) ---- */

#define LISTEN_TITLE "WapListen"
#define LISTEN_WAIT  50              /* tries of 100 ms */
#define GOT_USER     4               /* the listener's result code bits */
#define NO_DDE       8

static int   got_user, got_dde;
static PFNWP frame_proc;

/* The frame's messages, which the package posts to (subclassed). */
static MRESULT EXPENTRY listen_frame( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_USER + 1 ) { got_user = 1; return( 0 ); }
    if( msg == WM_DDE_TERMINATE ) { got_dde = 1; WinPostMsg( hwnd, WM_QUIT, 0, 0 ); return( 0 ); }
    return( frame_proc( hwnd, msg, mp1, mp2 ) );
}

static MRESULT EXPENTRY listen_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_TIMER ) { WinPostMsg( hwnd, WM_QUIT, 0, 0 ); return( 0 ); }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* `listen`: a frame on the task list for a few seconds; its result code
 * says which messages reached it. */
static int run_listener( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_TASKLIST;
    HWND  client, frame;
    QMSG  qmsg;

    WinRegisterClass( hab, "WapListen", listen_proc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fl, "WapListen", LISTEN_TITLE, 0, 0, 0, &client );
    if( !frame ) return( 2 );
    frame_proc = WinSubclassWindow( frame, listen_frame );
    WinStartTimer( hab, client, 1, LISTEN_WAIT * 100 );
    while( WinGetMsg( hab, &qmsg, 0, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( ( got_user ? GOT_USER : 0 ) | ( got_dde ? 0 : NO_DDE ) );
}

/* The frame of the switch entry titled LISTEN_TITLE, or 0. */
static HWND find_listener( HAB hab )
{
    static char buf[ 8192 ];
    PSWBLOCK    block = ( PSWBLOCK )buf;
    ULONG       i, n = WinQuerySwitchList( hab, block, sizeof( buf ) );
    for( i = 0; i < n && i < block->cswentry; i++ ) {
        if( strcmp( block->aswentry[ i ].swctl.szSwtitle, LISTEN_TITLE ) == 0 )
            return( block->aswentry[ i ].swctl.hwnd );
    }
    return( 0 );
}

static void check_messages( void )
{
    HAB         hab = WinInitialize( 0 );
    HMQ         hmq = WinCreateMsgQueue( hab, 0 );
    char        args[] = "C:\\TOOLS\\WAP_HELLO.EXE\0listen\0", failed[ 64 ];
    RESULTCODES result;
    PID         pid;
    HWND        target = 0;
    int         i;

    if( DosExecPgm( failed, sizeof( failed ), EXEC_ASYNCRESULT, args, NULL, &result, "C:\\TOOLS\\WAP_HELLO.EXE" ) != NO_ERROR ) {
        check( "it starts a listener outside the package", 0 );
        return;
    }
    for( i = 0; i < LISTEN_WAIT && !( target = find_listener( hab ) ); i++ ) DosSleep( 100 );
    check( "it finds the listener's window", target != 0 );
    check( "a message of its own does not reach another program's window",
           !WinPostMsg( target, WM_USER + 1, 0, 0 ) );
    check( "a DDE message does", target && WinPostMsg( target, WM_DDE_TERMINATE, 0, 0 ) );
    check( "the listener got only that",
           DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &result, &pid, result.codeTerminate ) == NO_ERROR
           && result.codeResult == 0 );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* The manifest grants reading C:\ and no network (pkg/WAP.TOML). */
static void check_permissions( void )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        found = 1, action;
    HFILE        file;
    APIRET       rc;
    int          s;
    rc = DosFindFirst( "C:\\*", &dir, FILE_DIRECTORY, &ff, sizeof( ff ), &found, FIL_STANDARD );
    check( "it may read drive C (granted)", rc == NO_ERROR );
    if( rc == NO_ERROR ) DosFindClose( dir );
    rc = DosOpen( "C:\\OUTSIDE.TXT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                  OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    check( "but not write outside its data folder", rc != NO_ERROR );
    s = socket( PF_INET, SOCK_STREAM, 0 );
    check( "and has no network", s < 0 );
    if( s >= 0 ) soclose( s );
}

/* Whether file `name` can be opened: made new (`make`), or read. */
static int opens( const char *name, int make )
{
    HFILE  file;
    ULONG  action;
    APIRET rc = DosOpen( ( PCSZ )name, &file, &action, 0, FILE_NORMAL,
                         make ? OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS : OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                         ( make ? OPEN_ACCESS_WRITEONLY : OPEN_ACCESS_READONLY ) | OPEN_SHARE_DENYNONE, NULL );
    if( rc == NO_ERROR ) DosClose( file );
    return( rc == NO_ERROR );
}

/* The default sandbox (ADR-0211 decision 1): what a package whose manifest
 * grants nothing gets, as one set. `self` is the program's own path in
 * its package's folder. */
static void check_default_sandbox( const char *self )
{
    char  path[ 300 ];
    char *slash;
    PSZ   tmp = NULL;
    int   s;
    check( "its own package is readable", opens( self, 0 ) );
    strcpy( path, self );
    slash = strrchr( path, '\\' );
    strcpy( slash ? slash + 1 : path, "NEW.TXT" );
    check( "and not writable", !opens( path, 1 ) );
    check( "its data folder is writable", opens( "DEFAULT.TXT", 1 ) && opens( "DEFAULT.TXT", 0 ) );
    DosScanEnv( ( PCSZ )"TMP", &tmp );
    snprintf( path, sizeof( path ), "%s\\T.TMP", tmp ? ( char * )tmp : "?" );
    check( "TMP names a folder it may write", tmp != NULL && opens( path, 1 ) );
    check( "a file of drive C outside them is not readable", !opens( "C:\\OUTSIDE.TXT", 0 ) );
    check( "nor may one be made there", !opens( "C:\\MADE.TXT", 1 ) );
    check( "Warpine's C:\\OS2 is not writable", !opens( "C:\\OS2\\MADE.TXT", 1 ) );
    check( "another package's data is not readable", !opens( "C:\\WARPINE\\DATA\\org.warpine.tests.other\\SECRET.TXT", 0 ) );
    s = socket( PF_INET, SOCK_STREAM, 0 );
    check( "it has no network", s < 0 );
    if( s >= 0 ) soclose( s );
    check( "its user profile takes a value", PrfWriteProfileString( HINI_USERPROFILE, ( PCSZ )"WapBare", ( PCSZ )"Key", ( PCSZ )"value" ) );
}

/* Format 4's grants (ADR-0211 decision 2), from a manifest with
 * files = ["documents/WapHello:create", "pictures:ro"] and
 * network = "loopback". */
static void check_format4( void )
{
    struct sockaddr_in at;
    int                listener, client, far, len = sizeof( at );
    check( "a :create folder was made and takes a file", opens( "C:\\Documents\\WapHello\\MADE.TXT", 1 ) );
    check( "the named folder above it is not granted", !opens( "C:\\Documents\\ABOVE.TXT", 1 ) );
    check( "a read-only named folder is readable", opens( "C:\\Pictures\\P.TXT", 0 ) );
    check( "and not writable", !opens( "C:\\Pictures\\NEW.TXT", 1 ) );
    check( "a file outside the grants is not readable", !opens( "C:\\OUTSIDE.TXT", 0 ) );
    memset( &at, 0, sizeof( at ) );
    at.sin_family = AF_INET;
    at.sin_addr.s_addr = htonl( INADDR_LOOPBACK );
    listener = socket( PF_INET, SOCK_STREAM, 0 );
    client = socket( PF_INET, SOCK_STREAM, 0 );
    far = socket( PF_INET, SOCK_STREAM, 0 );
    check( "loopback: Internet sockets are made", listener >= 0 && client >= 0 && far >= 0 );
    check( "a listener on 127.0.0.1",
           bind( listener, ( struct sockaddr * )&at, sizeof( at ) ) == 0 && listen( listener, 1 ) == 0
           && getsockname( listener, ( struct sockaddr * )&at, &len ) == 0 && at.sin_port != 0 );
    check( "is connected to", connect( client, ( struct sockaddr * )&at, sizeof( at ) ) == 0 );
    at.sin_addr.s_addr = htonl( 0xC0000201UL );   /* 192.0.2.1, TEST-NET-1 */
    at.sin_port = htons( 80 );
    check( "no other address is reached", connect( far, ( struct sockaddr * )&at, sizeof( at ) ) != 0 );
    if( listener >= 0 ) soclose( listener );
    if( client >= 0 ) soclose( client );
    if( far >= 0 ) soclose( far );
}

/* The format-4 package under the user's overrides (ADR-0211 decision 4:
 * the test's settings deny it pictures and its network, and allow it
 * C:\EXTRA to write): a denial wins over the manifest. */
static void check_overrides( void )
{
    check( "a grant the user did not touch holds", opens( "C:\\Documents\\WapHello\\MADE.TXT", 1 ) );
    check( "a denied named folder is not readable", !opens( "C:\\Pictures\\P.TXT", 0 ) );
    check( "an allowed folder takes a file", opens( "C:\\EXTRA\\E.TXT", 1 ) );
    check( "a file outside both is not readable", !opens( "C:\\OUTSIDE.TXT", 0 ) );
    check( "the denied network: no Internet socket", socket( PF_INET, SOCK_STREAM, 0 ) < 0 );
}

/* A program outside packages with a permissions file beside it
 * (`WAP_HELLO.PERMISSIONS`, ADR-0211 decision 6): one folder to write and
 * no network, in place of the drives. */
static void check_program( void )
{
    check( "the granted folder takes a file", opens( "C:\\PermGrant\\NEW.TXT", 1 ) );
    check( "a file outside the grants is not readable", !opens( "C:\\OUTSIDE.TXT", 0 ) );
    check( "nor is one made there", !opens( "C:\\NEWOUT.TXT", 1 ) );
    check( "Warpine's own folder is kept from it", DosCreateDir( ( PCSZ )"C:\\OS2\\PROGDIR", NULL ) != NO_ERROR );
    check( "no network: no Internet socket", socket( PF_INET, SOCK_STREAM, 0 ) < 0 );
    check( "the user's profile is still its profile",
           PrfWriteProfileString( HINI_USERPROFILE, ( PCSZ )"WapHello", ( PCSZ )"Program", ( PCSZ )"1" ) );
    /* A package it starts would run with its own manifest's grants, wider
     * than this program's: it is refused (the test reads why). */
    if( exists( "C:\\PermGrant\\FOUR.WAP" ) ) run_cmd( "C:\\PermGrant\\FOUR.WAP format4" );
}

int main( int argc, char *argv[] )
{
    if( argc > 1 && strcmp( argv[ 1 ], "program" ) == 0 ) {
        check_program();
        printf( "wap_hello: program %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[ 1 ], "overrides" ) == 0 ) {
        check_overrides();
        printf( "wap_hello: overrides %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[ 1 ], "format4" ) == 0 ) {
        check_format4();
        printf( "wap_hello: format 4 %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[ 1 ], "default" ) == 0 ) {
        check_default_sandbox( argv[ 0 ] );
        printf( "wap_hello: default sandbox %d/%d\n", passed, total );
        return( passed == total ? 0 : 1 );
    }
    /* A child the package started: is it the program it was asked for? */
    if( argc > 2 && strcmp( argv[ 1 ], "child" ) == 0 ) {
        PTIB tib;
        PPIB pib;
        char name[ 260 ];
        DosGetInfoBlocks( &tib, &pib );
        return( DosQueryModuleName( pib->pib_hmte, sizeof( name ), name ) == NO_ERROR
                && strcmp( name, argv[ 2 ] ) == 0 && WapAdd( 1, 2 ) == 3 ? 0 : 3 );
    }
    /* Started by a package's program: make file argv[2]. */
    if( argc > 2 && strcmp( argv[ 1 ], "write" ) == 0 ) {
        HFILE  file;
        ULONG  action;
        APIRET rc = DosOpen( argv[ 2 ], &file, &action, 0, FILE_NORMAL,
                             OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                             OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
        if( rc == NO_ERROR ) DosClose( file );
        return( ( int )rc );
    }
    if( argc > 1 && strcmp( argv[ 1 ], "listen" ) == 0 ) return( run_listener() );
    check( "the package's DLL greets", strcmp( WapGreet(), "Hello from WAPGREET.DLL" ) == 0 );
    check( "and adds", WapAdd( 40, 2 ) == 42 );
    if( argc > 1 && strcmp( argv[ 1 ], "package" ) == 0 ) check_package( argv[ 0 ] );
    if( argc > 2 && strcmp( argv[ 2 ], "enforced" ) == 0 ) check_permissions();
    printf( "wap_hello: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
