/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * main.c - wps_shell_test (ADR-0162): a program's Workplace object calls
 * carried out by the Workplace Shell process. The program links no
 * Workplace classes: its WinCreateObject, WinSetObjectData, WinOpenObject
 * and WinDestroyObject go to WPSHELL.EXE over \PIPE\WARPINE\WPS, which
 * loads Memo from WPSMEMO.DLL (registered here), makes the object, applies
 * the change, opens its Settings view and frees it. The test that runs it
 * reads the shell's log for what the shell did.
 *
 *   wps_shell_test early   before any shell runs: a Memo only recorded
 *                          (ADR-0130), which the shell makes at its start
 *   wps_shell_test         with the shell running
 *   wps_shell_test ondemand
 *                          no shell running, but one installed in
 *                          C:\WARPINE\SHELL: WinOpenObject starts it
 *                          (ADR-0162 addendum), and it stays running
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define MEMO_ID       "<WRP_SHELL_MEMO>"
#define EARLY_ID      "<WRP_EARLY_MEMO>"
#define LATE_ID       "<WRP_LATE_MEMO>"
#define OPEN_SETTINGS 2

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "%s: %s\n", ok ? "ok" : "FAIL", what );
}

int main( int argc, char **argv )
{
    HOBJECT h;
    check( "WinRegisterObjectClass", WinRegisterObjectClass( "Memo", "WPSMEMO" ) );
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
    check( "WinDestroyObject: the object recorded before the shell started",
           WinDestroyObject( WinQueryObject( EARLY_ID ) ) && WinQueryObject( EARLY_ID ) == NULLHANDLE );
    printf( "wps_shell_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
