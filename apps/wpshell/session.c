/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * session.c - session restore for WPSHELL /DESKTOP (ADR-0199).
 *
 * At Shut down the shell marks the user profile (wrp_wps_mark_session,
 * WPSCLS.DLL) and each program's Warpine, taking WM_SAVEAPPLICATION for
 * one of its FCF_TASKLIST frames, records itself under WrpWPS:Session as
 * P<n> (src/loader/session_record.rs: PROGRAM=, PARAMETERS=, STARTUPDIR=
 * and POS=x,y,cx,cy,state lines). The next desktop clears the mark, takes
 * the records and deletes them, so a record that fails is not tried
 * again, and, as the Restore setting says (always, ask, the default, or
 * never), starts the programs again with WinStartApp, their first frame at
 * its place (swpInitial, SAF_MINIMIZED / SAF_MAXIMIZED).
 *
 * The records are checked here as the loader's decoder checks them:
 * programs on a drive, outside C:\WARPINE\SHELL, no line breaks, bounded
 * fields and coordinates; anything else is dropped.
 *
 *   WPSHELL /RESTORE ALWAYS|ASK|NEVER   set the Restore setting
 */
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include "session.h"

#define SESSION_APP     "WrpWPS:Session"
#define SESSION_MARK    "Recording"
#define SESSION_SETTING "Restore"
#define MAX_ENTRIES     32
#define MAX_PER_PROGRAM 4    /* records of one program (a package), of MAX_ENTRIES */
/* session_record.rs's bounds. */
#define MAX_PROGRAM 260
#define MAX_PARAMS  1024
#define MAX_DIR     260
#define MAX_RECORD  ( MAX_PROGRAM + MAX_PARAMS + MAX_DIR + 128 )
#define MAX_COORD   ( 1L << 20 )
#define APPS_FOLDER "C:\\WARPINE\\APPS\\"
#define APPS_LEN    16

typedef struct {
    char program[MAX_PROGRAM + 1];
    char params[MAX_PARAMS + 1];
    char dir[MAX_DIR + 1];
    LONG x, y, cx, cy, state;
} ENTRY;

static int has_control( const char *s )
{
    for( ; *s; s++ ) if( (unsigned char)*s < 0x20 || *s == 0x7F ) return( 1 );
    return( 0 );
}

/* An absolute path on a drive: X:\... */
static int on_drive( const char *s )
{
    return( isalpha( (unsigned char)s[0] ) && s[1] == ':' && s[2] == '\\' );
}

/* session_record.rs's canonical: X:\ then parts joined by single
 * backslashes, none empty, "." or "..", and no '/': the one spelling of
 * its file, so the Shell's folder cannot be named another way. */
static int canonical( const char *p )
{
    const char *c, *part;
    if( !on_drive( p ) || strchr( p, '/' ) ) return( 0 );
    if( p[3] == 0 ) return( 1 );
    for( part = c = p + 3; ; c++ ) {
        if( *c == '\\' || *c == 0 ) {
            size_t len = (size_t)( c - part );
            if( len == 0 || ( len == 1 && part[0] == '.' ) || ( len == 2 && part[0] == '.' && part[1] == '.' ) ) return( 0 );
            if( *c == 0 ) return( 1 );
            part = c + 1;
        }
    }
}

/* session_record.rs's allowed_program: an .EXE, or an installed package's
 * .WAP in C:\WARPINE\APPS (ADR-0199 addendum). */
static int allowed_program( const char *p )
{
    size_t n = strlen( p );
    int    package;
    if( n <= 3 || n > MAX_PROGRAM || !canonical( p ) || has_control( p ) ) return( 0 );
    package = n > APPS_LEN && strnicmp( p, APPS_FOLDER, APPS_LEN ) == 0 && !strchr( p + APPS_LEN, '\\' )
              && stricmp( p + n - 4, ".WAP" ) == 0;
    if( stricmp( p + n - 4, ".EXE" ) != 0 && !package ) return( 0 );
    if( strnicmp( p, "C:\\WARPINE\\SHELL\\", 17 ) == 0 ) return( 0 );
    return( 1 );
}

static int copy_field( char *to, size_t max, const char *from, size_t n )
{
    if( n > max ) return( 0 );
    memcpy( to, from, n );
    to[n] = 0;
    return( 1 );
}

/* A number of POS: digits with an optional '-', ended by ',' or the end. */
static int number( const char **s, LONG *v, char end )
{
    char *e;
    long  n;
    if( !( isdigit( (unsigned char)**s ) || ( **s == '-' && isdigit( (unsigned char)( *s )[1] ) ) ) ) return( 0 );
    n = strtol( *s, &e, 10 );
    if( *e != end || n > MAX_COORD || n < -MAX_COORD ) return( 0 );
    *v = n;
    *s = end ? e + 1 : e;
    return( 1 );
}

/* session_record.rs's decode. */
static int decode( char *rec, ULONG len, ENTRY *e )
{
    char *line, *next;
    int   seen = 0;
    const char *pos = NULL;
    if( len > MAX_RECORD ) return( 0 );
    if( len && rec[len - 1] == 0 ) len--;
    rec[len] = 0;
    if( strlen( rec ) != len ) return( 0 );
    memset( e, 0, sizeof( *e ) );
    for( line = rec; *line; line = next ) {
        char  *eq;
        size_t n;
        int    bit;
        next = strchr( line, '\n' );
        if( next ) *next++ = 0; else next = line + strlen( line );
        if( !*line ) continue;
        if( !( eq = strchr( line, '=' ) ) ) return( 0 );
        *eq++ = 0;
        n = strlen( eq );
        if( strcmp( line, "PROGRAM" ) == 0 ) { bit = 1; if( !copy_field( e->program, MAX_PROGRAM, eq, n ) ) return( 0 ); }
        else if( strcmp( line, "PARAMETERS" ) == 0 ) { bit = 2; if( !copy_field( e->params, MAX_PARAMS, eq, n ) ) return( 0 ); }
        else if( strcmp( line, "STARTUPDIR" ) == 0 ) { bit = 4; if( !copy_field( e->dir, MAX_DIR, eq, n ) ) return( 0 ); }
        else if( strcmp( line, "POS" ) == 0 ) { bit = 8; pos = eq; }
        else return( 0 );
        if( seen & bit ) return( 0 );
        seen |= bit;
    }
    if( !( seen & 1 ) || !pos ) return( 0 );
    if( !number( &pos, &e->x, ',' ) || !number( &pos, &e->y, ',' ) || !number( &pos, &e->cx, ',' )
        || !number( &pos, &e->cy, ',' ) || !number( &pos, &e->state, 0 ) ) return( 0 );
    if( e->cx < 0 || e->cy < 0 || e->state < 0 || e->state > 2 ) return( 0 );
    if( !allowed_program( e->program ) || has_control( e->params ) || has_control( e->dir ) ) return( 0 );
    if( e->dir[0] && !canonical( e->dir ) ) return( 0 );
    return( 1 );
}

/* How much of `program` names what it belongs to: up to the end of its
 * .WAP for a package's program (X.WAP, X.WAP\BIN\TOOL.EXE), else all. */
static size_t owner_length( const char *program )
{
    const char *p;
    for( p = program; *p; p++ )
        if( strnicmp( p, ".WAP", 4 ) == 0 && ( !p[4] || p[4] == '\\' ) ) return( (size_t)( p - program ) + 4 );
    return( (size_t)( p - program ) );
}

int session_record( const char *program, const char *params, const char *pos )
{
    static char rec[MAX_RECORD + 1], old[MAX_RECORD + 1];
    char        mark[4], key[16];
    ENTRY       e, o;
    ULONG       i, len, slot = MAX_ENTRIES, same = 0;
    size_t      owner;
    int         n;
    PrfQueryProfileString( HINI_USERPROFILE, SESSION_APP, SESSION_MARK, "", mark, sizeof( mark ) );
    if( strcmp( mark, "1" ) != 0 ) return( 0 );
    /* As session_record.rs's encode writes a program's own record. */
    n = snprintf( rec, sizeof( rec ), "PROGRAM=%s\nPARAMETERS=%s\nSTARTUPDIR=\nPOS=%s\n", program, params, pos );
    if( n < 0 || n >= (int)sizeof( rec ) ) return( 0 );
    memcpy( old, rec, (size_t)n + 1 );
    if( !decode( old, (ULONG)n, &e ) ) return( 0 );
    /* This program once, and at most MAX_ENTRIES, under keys S<n> of the
     * Shell's own: the programs' own P<n> are written under the profile's
     * lock, held across their search for a free key, which the Shell
     * cannot take. A package has at most MAX_PER_PROGRAM of them, all its
     * programs together, so none can take every slot (code reviews
     * 2026-12-16, 2026-12-17). */
    owner = owner_length( e.program );
    for( i = 0; i < MAX_ENTRIES; i++ ) {
        snprintf( key, sizeof( key ), "S%lu", (unsigned long)i );
        len = MAX_RECORD;
        if( PrfQueryProfileData( HINI_USERPROFILE, SESSION_APP, key, old, &len ) ) {
            if( decode( old, len, &o ) && owner_length( o.program ) == owner
                && strnicmp( o.program, e.program, owner ) == 0 ) {
                if( stricmp( o.program, e.program ) == 0 && strcmp( o.params, e.params ) == 0 ) return( 1 );
                same++;
            }
        } else if( slot == MAX_ENTRIES ) {
            slot = i;
        }
    }
    if( slot == MAX_ENTRIES || same >= MAX_PER_PROGRAM ) return( 0 );
    snprintf( key, sizeof( key ), "S%lu", (unsigned long)slot );
    return( PrfWriteProfileData( HINI_USERPROFILE, SESSION_APP, key, rec, (ULONG)n ) != FALSE );
}

int session_set_restore( const char *how )
{
    const char *v = stricmp( how, "ALWAYS" ) == 0 ? "always" : stricmp( how, "ASK" ) == 0 ? "ask"
                  : stricmp( how, "NEVER" ) == 0 ? "never" : NULL;
    if( !v ) {
        printf( "wpshell: /RESTORE takes ALWAYS, ASK or NEVER\n" );
        return( 1 );
    }
    if( !PrfWriteProfileString( HINI_USERPROFILE, SESSION_APP, SESSION_SETTING, v ) ) {
        printf( "wpshell: the Restore setting was not written\n" );
        return( 1 );
    }
    printf( "wpshell: Restore=%s\n", v );
    return( 0 );
}

static HAPP start_entry( const ENTRY *e )
{
    PROGDETAILS pd;
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = PROG_DEFAULT;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszExecutable = (PSZ)e->program;
    pd.pszParameters = (PSZ)e->params;
    pd.pszStartupDir = e->dir[0] ? (PSZ)e->dir : NULL;
    if( e->cx > 0 && e->cy > 0 ) {
        pd.swpInitial.fl = SWP_MOVE | SWP_SIZE;
        pd.swpInitial.x = e->x;
        pd.swpInitial.y = e->y;
        pd.swpInitial.cx = e->cx;
        pd.swpInitial.cy = e->cy;
    }
    return( WinStartApp( NULLHANDLE, &pd, NULL, NULL, SAF_INSTALLEDCMDLINE
                         | ( e->state == 1 ? SAF_MINIMIZED : 0 ) | ( e->state == 2 ? SAF_MAXIMIZED : 0 ) ) );
}

const char *session_restore( HWND owner )
{
    static char status[96];
    static char rec[MAX_RECORD + 1];
    static ENTRY entries[2 * MAX_ENTRIES];
    char  key[16], how[16];
    ULONG n = 0, started = 0, i, len;
    /* The mark first: no program of this session records itself until the
     * next Shut down. */
    PrfWriteProfileData( HINI_USERPROFILE, SESSION_APP, SESSION_MARK, NULL, 0 );
    /* The programs' own records, P<n>, then the packages' by the Shell, S<n>. */
    for( i = 0; i < 2 * MAX_ENTRIES; i++ ) {
        snprintf( key, sizeof( key ), "%c%lu", i < MAX_ENTRIES ? 'P' : 'S', (unsigned long)( i % MAX_ENTRIES ) );
        len = MAX_RECORD;
        if( PrfQueryProfileData( HINI_USERPROFILE, SESSION_APP, key, rec, &len ) ) {
            if( decode( rec, len, &entries[n] ) ) n++;
            PrfWriteProfileData( HINI_USERPROFILE, SESSION_APP, key, NULL, 0 );
        }
    }
    if( !n ) return( "no session to restore" );
    PrfQueryProfileString( HINI_USERPROFILE, SESSION_APP, SESSION_SETTING, "ask", how, sizeof( how ) );
    if( stricmp( how, "never" ) == 0 ) {
        snprintf( status, sizeof( status ), "%lu programs of the last session not restored (Restore=never)", (unsigned long)n );
        return( status );
    }
    if( stricmp( how, "always" ) != 0 ) {
        snprintf( status, sizeof( status ), "Start the %lu program%s open when the last session was shut down again?", (unsigned long)n,
                  n == 1 ? "" : "s" );
        if( WinMessageBox( HWND_DESKTOP, owner, status, "Restore the session", 0, MB_YESNO | MB_ICONQUESTION | MB_MOVEABLE )
            != MBID_YES ) {
            snprintf( status, sizeof( status ), "%lu programs of the last session not restored", (unsigned long)n );
            return( status );
        }
    }
    for( i = 0; i < n; i++ ) {
        if( start_entry( &entries[i] ) ) started++;
        else printf( "wpshell: %s not restored\n", entries[i].program );
    }
    snprintf( status, sizeof( status ), "%lu of %lu programs of the last session restored", (unsigned long)started, (unsigned long)n );
    return( status );
}
