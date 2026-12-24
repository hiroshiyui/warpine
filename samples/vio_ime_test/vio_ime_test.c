/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * vio_ime_test — Warpine's input methods in a text window (ADR-0215 stage
 * 2), typed into by tests/integration/own_builds.rs with the test engine
 * (samples/we_test_engine) in use.
 *
 * It reads four times: a line (KbdStringIn), a line with echo off as a
 * password is, single keys until Enter (KbdCharIn), and a line of its
 * standard input (DosRead). What each got goes into C:\IME.TXT:
 *
 *   line [<text>]
 *
 * and so on for hidden, keys and read, then "end". Started with the argument
 * "parent" it runs itself once more (DosExecPgm) and waits: the same reads
 * are a child's then, which gets the window's keys from its parent.
 */
#define INCL_DOS
#define INCL_KBD
#define INCL_VIO
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define RESULT     "C:\\IME.TXT"
#define TEXT_MAX   80
#define ECHO_ON    0x0001
#define ECHO_OFF   0x0002

static char result[1024];

static void say( const char *s ) { VioWrtTTY( (PCH)s, strlen( s ), 0 ); }

static void got( const char *what, const char *text )
{
    sprintf( result + strlen( result ), "%s [%s]\r\n", what, text );
    say( "\r\n" );
}

static void echo( USHORT mode )
{
    KBDINFO info;
    memset( &info, 0, sizeof( info ) );
    info.cb = sizeof( info );
    info.fsMask = mode;
    KbdSetStatus( &info, 0 );
}

static void string_in( const char *what )
{
    char          text[TEXT_MAX];
    STRINGINBUF   n;
    say( what );
    say( "? " );
    memset( text, 0, sizeof( text ) );
    n.cb = sizeof( text ) - 1;
    n.cchIn = 0;
    KbdStringIn( text, &n, IO_WAIT, 0 );
    text[n.cchIn] = 0;
    got( what, text );
}

static void write_result( void )
{
    HFILE hf;
    ULONG action, done;
    if( DosOpen( RESULT, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL ) ) return;
    DosWrite( hf, result, strlen( result ), &done );
    DosClose( hf );
}

int main( int argc, char *argv[] )
{
    char       text[TEXT_MAX];
    KBDKEYINFO key;
    ULONG      n, i = 0;

    if( argc > 1 ) {
        RESULTCODES codes;
        char        failed[CCHMAXPATH];
        return( DosExecPgm( failed, sizeof( failed ), EXEC_SYNC, NULL, NULL, &codes, argv[0] ) );
    }
    string_in( "line" );
    echo( ECHO_OFF );
    string_in( "hidden" );
    echo( ECHO_ON );

    say( "keys? " );
    while( i < sizeof( text ) - 1 && KbdCharIn( &key, IO_WAIT, 0 ) == 0 && key.chChar != '\r' ) {
        VioWrtTTY( (PCH)&key.chChar, 1, 0 );
        text[i++] = key.chChar;
    }
    text[i] = 0;
    got( "keys", text );

    say( "read? " );
    for( i = 0; i < sizeof( text ) - 1 && DosRead( 0, text + i, 1, &n ) == 0 && n == 1 && text[i] != '\n'; ) {
        if( text[i] != '\r' ) i++;
    }
    text[i] = 0;
    got( "read", text );
    strcat( result, "end\r\n" );
    write_result();
    say( "done\r\n" );
    DosSleep( 1000 );
    return( 0 );
}
