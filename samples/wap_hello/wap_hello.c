/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wap_hello.c - the program of a Warpine Application Package (ADR-0165):
 * `make package` puts it, WAPGREET.DLL (in LIB/) and pkg/WAP.TOML into
 * wap_hello.wap with `wap build`. Run on its own, with the DLL beside it,
 * it checks the DLL answers. Run from its package with the argument
 * `package` (`warpine wap_hello.wap package`), it also checks it runs in
 * place (step 2b): the program and its DLL are named by their paths in the
 * package's folder, its files read there, and the folder refuses changes;
 * and that it starts in its data folder (step 4), where it keeps a file.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>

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
}

int main( int argc, char *argv[] )
{
    check( "the package's DLL greets", strcmp( WapGreet(), "Hello from WAPGREET.DLL" ) == 0 );
    check( "and adds", WapAdd( 40, 2 ) == 42 );
    if( argc > 1 && strcmp( argv[ 1 ], "package" ) == 0 ) check_package( argv[ 0 ] );
    printf( "wap_hello: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
