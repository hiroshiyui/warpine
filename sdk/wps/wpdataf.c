/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdataf.c - WPDataFile and M_WPDataFile (ADR-0129): a data file's
 * object. The code is Warpine's own, from the Workplace Shell Programming
 * Reference's descriptions.
 *
 * - Its default view is OPEN_RUNNING: opening it starts its associated
 *   program with the file's name (as a file dropped on the program,
 *   wppgm.c); a file with no associated program opens its Settings
 *   notebook instead (unverified).
 * - wpQueryAssociatedProgram looks through the program objects kept in
 *   the user profile: one whose association types (ASSOCTYPE) hold one of
 *   the file's types (its .TYPE, else pszDefaultType: -1 the system
 *   default "Plain Text", NULL none) is matched by type (2); else one whose
 *   name filters (ASSOCFILTER, "*" and "?" wildcards, case ignored) match
 *   the file's name is matched by name (1). Types before filters, the
 *   lowest handle first among equals, are Warpine's order (unverified).
 *   The program is returned awake and unlocked.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include "wpdataf.ih"
#include "wppgm.h"
#include "wpsint.h"

/* *pulHowMatched (the Reference). */
#define ASSOC_BY_FILTER 1
#define ASSOC_BY_TYPE   2
/* The system default type a file without one has (pszDefaultType -1). */
#define DEFAULT_TYPE    "Plain Text"
/* The most stored objects' keys read at once. */
#define KEYS_MAX        65536

/* `pat` (with "*" and "?") matches `s`, case ignored. */
static BOOL wild_match( const char *pat, const char *s )
{
    const char *star = NULL, *back = NULL;
    while( *s ) {
        char p = *pat, c = *s;
        if( p >= 'a' && p <= 'z' ) p = (char)( p - 'a' + 'A' );
        if( c >= 'a' && c <= 'z' ) c = (char)( c - 'a' + 'A' );
        if( p == '*' ) { star = ++pat; back = s; continue; }
        if( p && ( p == '?' || p == c ) ) { pat++; s++; continue; }
        if( !star ) return( FALSE );
        pat = star;
        s = ++back;
    }
    while( *pat == '*' ) pat++;
    return( *pat == '\0' );
}

/* An item of `list` (separated by `sep`) for which `test(item, arg)` holds,
 * copied to `out` (`cb` bytes); FALSE when none does. */
static BOOL list_find( const char *list, char sep, BOOL ( *test )( const char *, const char * ), const char *arg,
                       char *out, ULONG cb )
{
    char item[CCHMAXPATH];
    while( list && *list ) {
        const char *end = strchr( list, sep );
        size_t      n = end ? (size_t)( end - list ) : strlen( list );
        while( n && *list == ' ' ) { list++; n--; }
        while( n && list[n - 1] == ' ' ) n--;
        if( n && n < sizeof( item ) ) {
            memcpy( item, list, n );
            item[n] = '\0';
            if( test( item, arg ) ) {
                if( out && cb ) { strncpy( out, item, cb - 1 ); out[cb - 1] = '\0'; }
                return( TRUE );
            }
        }
        if( !end ) break;
        list = end + 1;
    }
    return( FALSE );
}

static BOOL same_type( const char *a, const char *b ) { return( stricmp( a, b ) == 0 ); }

/* One of the program's association types is one of `types` ('\n'-joined). */
static BOOL type_in( const char *assoc, const char *types )
{
    return( list_find( types, '\n', same_type, assoc, NULL, 0 ) );
}

/* The program objects stored in the user profile, in handle order, each
 * offered to `try` (awake and locked) until it returns TRUE; that one is
 * returned locked, the others unlocked. */
static WPObject *each_program( BOOL ( *try )( WPObject *, void * ), void *arg )
{
    ULONG     cb = 0;
    char     *keys, *k;
    WPObject *found = NULL;
    if( !PrfQueryProfileSize( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, NULL, &cb ) || cb == 0 || cb > KEYS_MAX ) return( NULL );
    if( !( keys = (char *)SOMMalloc( cb + 1 ) ) ) return( NULL );
    if( !PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, NULL, keys, &cb ) ) { SOMFree( keys ); return( NULL ); }
    keys[cb] = '\0';
    for( k = keys; !found && k < keys + cb && *k; k += strlen( k ) + 1 ) {
        HOBJECT   h = 0;
        WPObject *obj;
        const char *d;
        for( d = k; *d; d++ ) {
            int v = *d >= '0' && *d <= '9' ? *d - '0' : *d >= 'A' && *d <= 'F' ? *d - 'A' + 10
                  : *d >= 'a' && *d <= 'f' ? *d - 'a' + 10 : -1;
            if( v < 0 ) { h = 0; break; }
            h = h * 16 + (HOBJECT)v;
        }
        if( !h || !( obj = _wpclsQueryObject( _WPObject, h ) ) ) continue;
        if( _somIsA( obj, _WPProgram ) && try( obj, arg ) ) found = obj;
        else _wpUnlockObject( obj );
    }
    SOMFree( keys );
    return( found );
}

/* What a search compares: the file's types or its name, and where the
 * matching type or filter goes. */
struct assoc_search {
    const char *types;
    const char *name;
    char       *match;
    ULONG       cb;
};

static BOOL program_by_type( WPObject *prog, void *arg )
{
    struct assoc_search *s = (struct assoc_search *)arg;
    PSZ assoc = _wpQueryAssociationType( (WPProgram *)prog );
    return( assoc && s->types && list_find( assoc, ',', type_in, s->types, s->match, s->cb ) );
}

static BOOL program_by_filter( WPObject *prog, void *arg )
{
    struct assoc_search *s = (struct assoc_search *)arg;
    PSZ filter = _wpQueryAssociationFilter( (WPProgram *)prog );
    return( filter && list_find( filter, ',', wild_match, s->name, s->match, s->cb ) );
}

SOM_Scope WPObject *SOMLINK wpdf_wpQueryAssociatedProgram( WPDataFile *somSelf, ULONG ulView, PULONG pulHowMatched,
                                                           PSZ pszMatchString, ULONG cbMatchString, PSZ pszDefaultType )
{
    struct assoc_search s;
    char                name[CCHMAXPATH];
    PSZ                 types = _wpQueryType( (WPFileSystem *)somSelf );
    WPObject           *prog;
    (void)ulView;
    if( !_wpQueryFilename( (WPFileSystem *)somSelf, name, FALSE ) ) return( NULL );
    if( !types || !*types ) types = pszDefaultType == (PSZ)-1 ? (PSZ)DEFAULT_TYPE : pszDefaultType;
    s.types = types;
    s.name = name;
    s.match = pszMatchString;
    s.cb = cbMatchString;
    if( ( prog = each_program( program_by_type, &s ) ) != NULL ) {
        if( pulHowMatched ) *pulHowMatched = ASSOC_BY_TYPE;
    } else if( ( prog = each_program( program_by_filter, &s ) ) != NULL ) {
        if( pulHowMatched ) *pulHowMatched = ASSOC_BY_FILTER;
    } else {
        return( NULL );
    }
    _wpUnlockObject( prog );
    return( prog );
}

/* OPEN_RUNNING: the associated program started with the file; without
 * one, the Settings notebook. */
SOM_Scope HWND SOMLINK wpdf_wpOpen( WPDataFile *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    char      file[CCHMAXPATH], match[CCHMAXPATH];
    ULONG     how;
    WPObject *prog;
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_RUNNING ) return( WPDataFile_parent_WPFileSystem_wpOpen( somSelf, hwndCnr, ulView, param ) );
    prog = _wpQueryAssociatedProgram( somSelf, ulView, &how, match, sizeof( match ), (PSZ)-1 );
    if( !prog ) return( WPDataFile_parent_WPFileSystem_wpOpen( somSelf, hwndCnr, OPEN_SETTINGS, param ) );
    if( !_wpQueryFilename( (WPFileSystem *)somSelf, file, TRUE ) ) return( NULLHANDLE );
    return( (HWND)wrp_wps_start_with_file( prog, file ) );
}

/* The title the Reference gives the class's template. */
SOM_Scope PSZ SOMLINK wpdfM_wpclsQueryTitle( M_WPDataFile *somSelf )
{
    (void)somSelf;
    return( "Data file" );
}

/* The help panel of data files in Warpine's WPHELP.HLP (ADR-0143). */
SOM_Scope ULONG SOMLINK wpdfM_wpclsQueryDefaultHelp( M_WPDataFile *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_DATAFILE, HelpPanelId, HelpLibrary ) );
}

/* A data file opens with its program (OPEN_RUNNING). */
SOM_Scope ULONG SOMLINK wpdfM_wpclsQueryDefaultView( M_WPDataFile *somSelf )
{
    (void)somSelf;
    return( OPEN_RUNNING );
}
