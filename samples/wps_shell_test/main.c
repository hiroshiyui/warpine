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
 * Started as WPSHELL.EXE, it is that broken shell: it notes its start in
 * C:\FAKESHELL.LOG, never serves the pipe, and ends once C:\FAKESHELL.STP
 * exists (or after 60 s).
 */
#include <os2.h>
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

int main( int argc, char **argv )
{
    HOBJECT h;
    if( ends_with( argv[0], "WPSHELL.EXE" ) ) return( broken_shell() );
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
    check( "WinDestroyObject: the object recorded before the shell started",
           WinDestroyObject( WinQueryObject( EARLY_ID ) ) && WinQueryObject( EARLY_ID ) == NULLHANDLE );
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
