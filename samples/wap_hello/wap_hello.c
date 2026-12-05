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
 * when its module name is NAME. With `package enforced` (a kernel with
 * Landlock), it also checks its manifest's permissions hold (step 6): it
 * reads drive C, writes nowhere but its data folder, and has no network.
 */
#include <os2.h>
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

int main( int argc, char *argv[] )
{
    /* A child the package started: is it the program it was asked for? */
    if( argc > 2 && strcmp( argv[ 1 ], "child" ) == 0 ) {
        PTIB tib;
        PPIB pib;
        char name[ 260 ];
        DosGetInfoBlocks( &tib, &pib );
        return( DosQueryModuleName( pib->pib_hmte, sizeof( name ), name ) == NO_ERROR
                && strcmp( name, argv[ 2 ] ) == 0 && WapAdd( 1, 2 ) == 3 ? 0 : 3 );
    }
    check( "the package's DLL greets", strcmp( WapGreet(), "Hello from WAPGREET.DLL" ) == 0 );
    check( "and adds", WapAdd( 40, 2 ) == 42 );
    if( argc > 1 && strcmp( argv[ 1 ], "package" ) == 0 ) check_package( argv[ 0 ] );
    if( argc > 2 && strcmp( argv[ 2 ], "enforced" ) == 0 ) check_permissions();
    printf( "wap_hello: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
