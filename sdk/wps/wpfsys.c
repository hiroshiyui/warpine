/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpfsys.c - WPFileSystem and M_WPFileSystem (ADR-0129): the objects of
 * files and directories, their state in the file's extended attributes.
 * The code is Warpine's own.
 *
 * - The object knows its file by its fully qualified name; the awake ones
 *   are listed by it (any case), so a file has one object.
 * - Its title is the file's name, or its .LONGNAME EA when the two differ
 *   (a title the file system cannot hold as a name); its types are its
 *   .TYPE EA (EAT_MVMT of EAT_ASCII); the rest of its state is a record
 *   (wpsint.h) in Warpine's own EA, WARPINE.WPSTATE.
 * - Changing the title of an initialized object renames the file (to the
 *   title, its unusable characters as '_'); wpFree deletes the file.
 * - wpclsNew makes a new file (a directory, for a WPFolder class) in the
 *   folder it is given, named by the title; wpQueryFolder gives the
 *   directory's folder. An object leaves its folder's content list when it
 *   is deleted or made dormant.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#define INCL_DOSERRORS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include "wpfsys.ih"
#include "wpdataf.h"
#include "wpfolder.h"
#include "wprootf.h"
#include "wpsint.h"

/* Warpine's EA for the rest of an object's state. */
#define STATE_EA     "WARPINE.WPSTATE"
#define LONGNAME_EA  ".LONGNAME"
#define TYPE_EA      ".TYPE"
/* The longest qualified name, its NUL included. */
#define MAX_PATH     260
/* An EA value's largest size (cbValue is 16 bits). */
#define MAX_EA_VALUE 0xFFFFUL
/* The most types .TYPE keeps. */
#define MAX_TYPES    64

/* ---- The awake objects, by file ---- */

typedef struct WrpFsAwake {
    struct WrpFsAwake *next;
    WPFileSystem      *obj;
    /* Its state restored (or set up): until then another thread asking
     * for the file waits for it rather than using it half made, or making
     * a second (round four, ADR-0191 rule 8). */
    BOOL               ready;
    /* The thread making it, which may use it before it is ready. */
    TID                maker;
} WrpFsAwake;

/* How long a thread waits for another's object of a file to be ready, in
 * steps of WAIT_STEP_MS (Warpine's choice, unverified). */
#define WAIT_STEPS   2000
#define WAIT_STEP_MS 1

static WrpFsAwake *awake_files;

static int same_path( const char *a, const char *b )
{
    for( ;; a++, b++ ) {
        char x = *a, y = *b;
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 'a' + 'A' );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 'a' + 'A' );
        if( x != y ) return( 0 );
        if( !x ) return( 1 );
    }
}

/* The awake file objects are read and changed in a critical section, so
 * the classes can be used from several threads at once. */
/* In the critical section. */
static WPFileSystem *awake_for_locked( const char *path )
{
    WrpFsAwake   *a;
    WPFileSystem *found = 0;
    for( a = awake_files; a && !found; a = a->next ) {
        PSZ name = WPFileSystemGetData( a->obj )->realName;
        if( name && same_path( name, path ) ) found = a->obj;
    }
    return( found );
}

static WPFileSystem *awake_for( const char *path )
{
    WPFileSystem *found;
    DosEnterCritSec();
    found = awake_for_locked( path );
    DosExitCritSec();
    return( found );
}

/* `obj`'s entry marked ready: its state is whole. */
static void mark_ready( WPFileSystem *obj )
{
    WrpFsAwake *a;
    DosEnterCritSec();
    for( a = awake_files; a; a = a->next ) if( a->obj == obj ) a->ready = TRUE;
    DosExitCritSec();
}

/* The awake object of `path`, locked, once it is ready; 0 when none is
 * listed. One still being made by another thread is waited for (at most
 * WAIT_STEPS); `*busy` says the wait ran out. */
static WPFileSystem *wait_awake( const char *path, BOOL *busy )
{
    ULONG step;
    TID   me = wrp_wps_this_thread();
    *busy = FALSE;
    for( step = 0; step < WAIT_STEPS; step++ ) {
        WrpFsAwake   *a;
        WPFileSystem *found = 0;
        BOOL          listed = FALSE;
        DosEnterCritSec();
        for( a = awake_files; a && !listed; a = a->next ) {
            PSZ name = WPFileSystemGetData( a->obj )->realName;
            if( name && same_path( name, path ) ) {
                listed = TRUE;
                /* One being freed is waited for: once gone, it is no longer
                 * listed (ADR-0191 addendum 2026-12-13). */
                if( ( a->ready || a->maker == me ) && !wrp_wps_dying_locked( (WPObject *)a->obj ) ) {
                    found = a->obj;
                    _wpLockObject( (WPObject *)found );
                }
            }
        }
        DosExitCritSec();
        if( !listed || found ) return( found );
        DosSleep( WAIT_STEP_MS );
    }
    *busy = TRUE;
    return( 0 );
}

BOOL wrp_wps_each_file_locked( BOOL ( *f )( WPObject *, void * ), void *arg )
{
    WrpFsAwake *a;
    for( a = awake_files; a; a = a->next ) if( !f( (WPObject *)a->obj, arg ) ) return( FALSE );
    return( TRUE );
}

static void forget( WPFileSystem *obj )
{
    WrpFsAwake **link, *gone = 0;
    DosEnterCritSec();
    link = &awake_files;
    while( *link ) {
        if( ( *link )->obj == obj ) { WrpFsAwake *a = *link; *link = a->next; a->next = gone; gone = a; }
        else link = &( *link )->next;
    }
    DosExitCritSec();
    while( gone ) { WrpFsAwake *next = gone->next; SOMFree( gone ); gone = next; }
}

/* The object's name a rename replaces, and its types a change replaces,
 * kept on its list of retired strings rather than freed: a thread that
 * read _realName without the critical section may still be using it
 * (ADR-0191 rule 8), and a details record points at the types (its Type
 * column, round nine S5) until it is refreshed. Freed with the object.
 * In the critical section. */
typedef struct WrpRetired { struct WrpRetired *next; PSZ name; } WrpRetired;

static void retire_string( WPFileSystemData *d, PSZ s )
{
    /* Its own list node, so the string's bytes stay as they were; without
     * memory for one it is freed, as before. */
    WrpRetired *r = s ? (WrpRetired *)SOMMalloc( sizeof( *r ) ) : 0;
    if( !r ) { if( s ) SOMFree( s ); return; }
    r->name = s;
    r->next = (WrpRetired *)d->retiredNames;
    d->retiredNames = r;
}

static void retire_name( WPFileSystemData *d ) { retire_string( d, d->realName ); }

static void free_retired( WPFileSystemData *d )
{
    WrpRetired *r = (WrpRetired *)d->retiredNames;
    while( r ) { WrpRetired *next = r->next; SOMFree( r->name ); SOMFree( r ); r = next; }
    d->retiredNames = 0;
}

static void follow_move( const char *old_name, const char *new_ );
static BOOL under( const char *path, const char *dir );

static char *copy_string( const char *s )
{
    size_t n = strlen( s ) + 1;
    char  *p = (char *)SOMMalloc( n );
    if( p ) memcpy( p, s, n );
    return( p );
}

/* The last part of a qualified name. */
static const char *last_part( const char *path )
{
    const char *p = strrchr( path, '\\' );
    return( p ? p + 1 : path );
}

/* The title a file's name gives: its last part, or a root directory's
 * whole path (X:\, which has no name: its folder was titled "", 2026-12-14;
 * Warpine's own, unverified). */
static const char *name_title( const char *path )
{
    const char *name = last_part( path );
    return( *name ? name : path );
}

/* ---- Extended attributes, through the Dos calls ---- */

/* EA name's value (SOMMalloc'd, at *len); NULL when the file has none. */
unsigned char *wrp_wps_read_ea( PSZ path, const char *name, ULONG *len )
{
    size_t         n = strlen( name );
    ULONG          cap = 4 + 8 + 256 + MAX_EA_VALUE + 8;
    unsigned char *gea = (unsigned char *)SOMMalloc( 4 + 5 + n + 1 + 3 );
    unsigned char *fea = (unsigned char *)SOMMalloc( cap );
    unsigned char *value = 0;
    EAOP2          op;
    if( gea && fea ) {
        ULONG list = (ULONG)( 4 + 5 + n + 1 ), zero = 0;
        memcpy( gea, &list, 4 );
        memcpy( gea + 4, &zero, 4 );
        gea[8] = (unsigned char)n;
        memcpy( gea + 9, name, n + 1 );
        memcpy( fea, &cap, 4 );
        op.fpGEA2List = (PGEA2LIST)gea;
        op.fpFEA2List = (PFEA2LIST)fea;
        op.oError = 0;
        if( DosQueryPathInfo( path, FIL_QUERYEASFROMLIST, &op, sizeof( op ) ) == NO_ERROR ) {
            FEA2  *f = op.fpFEA2List->list;
            ULONG  size = f->cbValue;
            ULONG  at = (ULONG)( (unsigned char *)f->szName - fea ) + f->cbName + 1;
            /* The value lies in what was read, else it is none. */
            if( at > cap || size > cap - at ) size = 0;
            if( size && ( value = (unsigned char *)SOMMalloc( size ) ) ) {
                memcpy( value, (unsigned char *)f->szName + f->cbName + 1, size );
                *len = size;
            }
        }
    }
    if( gea ) SOMFree( gea );
    if( fea ) SOMFree( fea );
    return( value );
}

/* EA name set to value (len bytes; 0 deletes it). */
BOOL wrp_wps_write_ea( PSZ path, const char *name, const void *value, ULONG len )
{
    size_t         n = strlen( name );
    ULONG          size = (ULONG)( 4 + 8 + n + 1 + len );
    unsigned char *list;
    EAOP2          op;
    APIRET         rc;
    if( len > MAX_EA_VALUE || n > 255 || !( list = (unsigned char *)SOMMalloc( size ) ) ) return( FALSE );
    memset( list, 0, 12 );
    memcpy( list, &size, 4 );
    list[9] = (unsigned char)n;
    list[10] = (unsigned char)( len & 0xFF );
    list[11] = (unsigned char)( len >> 8 );
    memcpy( list + 12, name, n + 1 );
    if( len ) memcpy( list + 12 + n + 1, value, len );
    op.fpGEA2List = 0;
    op.fpFEA2List = (PFEA2LIST)list;
    op.oError = 0;
    rc = DosSetPathInfo( path, FIL_QUERYEASIZE, &op, sizeof( op ), 0 );
    SOMFree( list );
    return( rc == NO_ERROR );
}

/* An EAT_ASCII value's text (NUL-terminated into buf); FALSE otherwise. */
static BOOL ascii_value( const unsigned char *v, ULONG len, char *buf, ULONG cap )
{
    USHORT type, n;
    if( len < 4 ) return( FALSE );
    memcpy( &type, v, 2 );
    memcpy( &n, v + 2, 2 );
    if( type != EAT_ASCII || (ULONG)n + 4 > len || n >= cap ) return( FALSE );
    memcpy( buf, v + 4, n );
    buf[n] = '\0';
    return( TRUE );
}

/* The title the file gives: .LONGNAME, else its name. */
static void file_title( WPFileSystem *somSelf, char *title )
{
    PSZ            path = WPFileSystemGetData( somSelf )->realName;
    ULONG          len = 0;
    unsigned char *v = wrp_wps_read_ea( path, LONGNAME_EA, &len );
    if( !v || !ascii_value( v, len, title, WP_MAX_TITLE ) ) {
        strncpy( title, name_title( path ), WP_MAX_TITLE - 1 );
        title[WP_MAX_TITLE - 1] = '\0';
    }
    if( v ) SOMFree( v );
}

static BOOL query_status( PSZ path, FILESTATUS3 *st )
{
    return( path && DosQueryPathInfo( path, FIL_STANDARD, st, sizeof( *st ) ) == NO_ERROR );
}

/* ---- WPFileSystem ---- */

SOM_Scope BOOL SOMLINK wpfs_wpQueryRealName( WPFileSystem *somSelf, PSZ pszFilename, PULONG pcb, BOOL fQualified )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    const char       *name;
    ULONG             need;
    if( !_realName || !pcb ) return( FALSE );
    name = fQualified ? _realName : last_part( _realName );
    need = (ULONG)strlen( name ) + 1;
    if( !pszFilename ) { *pcb = need; return( TRUE ); }
    if( *pcb < need ) { *pcb = need; return( FALSE ); }
    memcpy( pszFilename, name, need );
    *pcb = need;
    return( TRUE );
}

SOM_Scope PSZ SOMLINK wpfs_wpQueryFilename( WPFileSystem *somSelf, PSZ pszFilename, BOOL fQualified )
{
    ULONG cb = MAX_PATH;
    if( !pszFilename ) return( 0 );
    if( !_wpQueryRealName( somSelf, pszFilename, &cb, fQualified ) ) return( 0 );
    return( pszFilename );
}

/* Renames the file to pszName, in its directory. */
SOM_Scope BOOL SOMLINK wpfs_wpSetRealName( WPFileSystem *somSelf, PSZ pszName )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char              path[MAX_PATH], *copy;
    size_t            dir, n;
    if( !_realName || !pszName || !*pszName || strpbrk( pszName, "\\/:*?\"<>|" ) ) return( FALSE );
    dir = (size_t)( last_part( _realName ) - _realName );
    n = strlen( pszName );
    if( dir + n >= sizeof( path ) ) return( FALSE );
    memcpy( path, _realName, dir );
    memcpy( path + dir, pszName, n + 1 );
    if( strcmp( path, _realName ) == 0 ) return( TRUE );
    if( !( copy = copy_string( _realName ) ) ) return( FALSE );
    if( DosMove( _realName, path ) != NO_ERROR ) { SOMFree( copy ); return( FALSE ); }
    /* This object and the objects inside a renamed directory. */
    follow_move( copy, path );
    SOMFree( copy );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryAttr( WPFileSystem *somSelf )
{
    FILESTATUS3 st;
    return( query_status( WPFileSystemGetData( somSelf )->realName, &st ) ? st.attrFile : 0 );
}

/* The attributes set; the dates are left as they are (zeros). */
SOM_Scope BOOL SOMLINK wpfs_wpSetAttr( WPFileSystem *somSelf, ULONG attrFile )
{
    FILESTATUS3 st;
    memset( &st, 0, sizeof( st ) );
    st.attrFile = attrFile;
    if( DosSetPathInfo( WPFileSystemGetData( somSelf )->realName, FIL_STANDARD, &st, sizeof( st ), 0 ) != NO_ERROR )
        return( FALSE );
    /* Its Attributes column, and the views' Include criteria over it. */
    _wpCnrRefreshDetails( somSelf );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryFileSize( WPFileSystem *somSelf )
{
    FILESTATUS3 st;
    return( query_status( WPFileSystemGetData( somSelf )->realName, &st ) ? st.cbFile : 0 );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryEASize( WPFileSystem *somSelf )
{
    struct { FILESTATUS3 st; ULONG cbList; } info;
    PSZ path = WPFileSystemGetData( somSelf )->realName;
    if( !path || DosQueryPathInfo( path, FIL_QUERYEASIZE, &info, sizeof( info ) ) != NO_ERROR ) return( 0 );
    return( info.cbList );
}

/* One of the file's dates (which: 0 creation, 1 access, 2 write); 0, or
 * the error. */
static ULONG file_date( WPFileSystem *somSelf, int which, PFDATE fdate, PFTIME ftime )
{
    FILESTATUS3 st;
    PSZ         path = WPFileSystemGetData( somSelf )->realName;
    APIRET      rc;
    if( !path ) return( ERROR_FILE_NOT_FOUND );
    if( ( rc = DosQueryPathInfo( path, FIL_STANDARD, &st, sizeof( st ) ) ) != NO_ERROR ) return( rc );
    if( fdate ) *fdate = which == 0 ? st.fdateCreation : which == 1 ? st.fdateLastAccess : st.fdateLastWrite;
    if( ftime ) *ftime = which == 0 ? st.ftimeCreation : which == 1 ? st.ftimeLastAccess : st.ftimeLastWrite;
    return( NO_ERROR );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryCreation( WPFileSystem *somSelf, PFDATE fdate, PFTIME ftime )
{
    return( file_date( somSelf, 0, fdate, ftime ) );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryLastAccess( WPFileSystem *somSelf, PFDATE fdate, PFTIME ftime )
{
    return( file_date( somSelf, 1, fdate, ftime ) );
}

SOM_Scope ULONG SOMLINK wpfs_wpQueryLastWrite( WPFileSystem *somSelf, PFDATE fdate, PFTIME ftime )
{
    return( file_date( somSelf, 2, fdate, ftime ) );
}

/* .TYPE's types, joined by '\n' (read once, kept until wpSetType). */
/* The file's types from its .TYPE (separated by "\n"), in memory the
 * caller owns; NULL without them. */
static char *read_types( const char *realName )
{
    ULONG             len = 0, at, i;
    USHORT            type, count;
    unsigned char    *v;
    char             *out;
    if( !realName || !( v = wrp_wps_read_ea( (PSZ)realName, TYPE_EA, &len ) ) ) return( NULL );
    if( !( out = (char *)SOMMalloc( len + 1 ) ) ) { SOMFree( v ); return( NULL ); }
    out[0] = '\0';
    memcpy( &type, v, len >= 2 ? 2 : 0 );
    if( len >= 6 && type == EAT_MVMT ) {
        memcpy( &count, v + 4, 2 );
        for( i = 0, at = 6; i < count && i < MAX_TYPES; i++ ) {
            char   text[WP_MAX_TITLE];
            USHORT n = 0;
            if( at + 4 > len || !ascii_value( v + at, len - at, text, sizeof( text ) ) ) break;
            memcpy( &n, v + at + 2, 2 );
            if( out[0] ) strcat( out, "\n" );
            strcat( out, text );
            at += 4 + n;
        }
    } else {
        ascii_value( v, len, out, len + 1 );
    }
    SOMFree( v );
    return( out );
}

SOM_Scope PSZ SOMLINK wpfs_wpQueryType( WPFileSystem *somSelf )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char             *out;
    if( _types ) return( _types );
    if( !( out = read_types( _realName ) ) ) return( "" );
    _types = out;
    return( _types );
}

/* .TYPE as EAT_MVMT of EAT_ASCII ("" removes it); pfeal's EAs too. */
SOM_Scope BOOL SOMLINK wpfs_wpSetType( WPFileSystem *somSelf, PSZ pszTypes, PFEA2LIST pfeal )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    size_t            n = pszTypes ? strlen( pszTypes ) : 0;
    unsigned char    *v = (unsigned char *)SOMMalloc( 6 + n + 4 * MAX_TYPES );
    ULONG             at = 6;
    USHORT            count = 0, word;
    const char       *p = pszTypes;
    BOOL              ok;
    if( !v || !_realName ) { if( v ) SOMFree( v ); return( FALSE ); }
    while( p && *p && count < MAX_TYPES ) {
        const char *end = strchr( p, '\n' );
        USHORT      len = (USHORT)( end ? (size_t)( end - p ) : strlen( p ) );
        if( len ) {
            word = EAT_ASCII; memcpy( v + at, &word, 2 );
            memcpy( v + at + 2, &len, 2 );
            memcpy( v + at + 4, p, len );
            at += 4 + len;
            count++;
        }
        p = end ? end + 1 : 0;
    }
    word = EAT_MVMT; memcpy( v, &word, 2 );
    word = 0;        memcpy( v + 2, &word, 2 );
    memcpy( v + 4, &count, 2 );
    ok = wrp_wps_write_ea( _realName, TYPE_EA, v, count ? at : 0 );
    SOMFree( v );
    DosEnterCritSec();
    retire_string( somThis, _types );
    _types = 0;
    DosExitCritSec();
    if( ok && pfeal ) {
        EAOP2 op;
        op.fpGEA2List = 0;
        op.fpFEA2List = pfeal;
        op.oError = 0;
        ok = DosSetPathInfo( _realName, FIL_QUERYEASIZE, &op, sizeof( op ), 0 ) == NO_ERROR;
    }
    /* Its Type column, and the views' Include criteria over it. */
    if( ok ) _wpCnrRefreshDetails( somSelf );
    return( ok );
}

/* A character at a time: the trail byte of a double-byte one may be a
 * backslash's or a bar's. */
void wrp_wps_usable_name( char *name, ULONG cp )
{
    UCHAR lead[WRP_WPS_LEAD_BYTES];
    ULONG i, k, n = (ULONG)strlen( name );
    LONG  columns;
    wrp_wps_lead_bytes( cp, lead );
    for( i = 0; i < n; i += k ) {
        k = wrp_wps_character( name + i, n - i, cp, lead, &columns );
        if( k == 1 && ( (UCHAR)name[i] < ' ' || strchr( "\\/:*?\"<>|", name[i] ) ) ) name[i] = '_';
    }
}

/* The process's codepage, which its file names are in. */
static ULONG process_cp( void )
{
    ULONG cp[1] = { 0 }, got = 0;
    /* More may be prepared than fit: the first is the current one. */
    DosQueryCp( sizeof( cp ), cp, &got );
    return( cp[0] );
}

/* A file's name, in the process's codepage: not empty, and nothing in it
 * that a name cannot have, such as the folder of a path. */
BOOL wrp_wps_is_plain_name( const char *name )
{
    char usable[MAX_PATH];
    if( !*name || strlen( name ) >= sizeof( usable ) ) return( FALSE );
    strcpy( usable, name );
    wrp_wps_usable_name( usable, process_cp() );
    return( strcmp( usable, name ) == 0 && strcmp( name, "." ) != 0 && strcmp( name, ".." ) != 0 );
}

/* The file renamed to the title (unusable characters as '_'), then the
 * title set (saved: .LONGNAME when it differs from the name). */
SOM_Scope BOOL SOMLINK wpfs_wpSetTitleAndRenameFile( WPFileSystem *somSelf, PSZ pszNewTitle, ULONG fConfirmations )
{
    char name[WP_MAX_TITLE], shown[WP_MAX_TITLE];
    BOOL translated;
    (void)fConfirmations;
    if( !pszNewTitle || !*pszNewTitle || strlen( pszNewTitle ) >= WP_MAX_TITLE ) return( FALSE );
    strcpy( name, pszNewTitle );
    wrp_wps_usable_name( name, process_cp() );
    /* A title shown in the user's language goes with the object's place,
     * so it is asked for before that changes: the parent cannot. */
    snprintf( shown, sizeof( shown ), "%s", wrp_wps_shown_title( (WPObject *)somSelf ) );
    translated = strcmp( shown, _wpQueryTitle( somSelf ) ) != 0;
    if( !_wpSetRealName( somSelf, name ) ) return( FALSE );
    if( !WPFileSystem_parent_WPObject_wpSetTitle( somSelf, pszNewTitle ) ) return( FALSE );
    if( translated ) wrp_wps_retitle_views( (WPObject *)somSelf, shown, wrp_wps_shown_title( (WPObject *)somSelf ) );
    return( TRUE );
}

/* A title change on an initialized object renames the file; while the
 * object is made or restored, it only sets the title. */
SOM_Scope BOOL SOMLINK wpfs_wpSetTitle( WPFileSystem *somSelf, PSZ pszNewTitle )
{
    if( !_wpIsObjectInitialized( somSelf ) ) return( WPFileSystem_parent_WPObject_wpSetTitle( somSelf, pszNewTitle ) );
    return( _wpSetTitleAndRenameFile( somSelf, pszNewTitle, 0 ) );
}

/* Every drive keeps extended attributes. */
SOM_Scope ULONG SOMLINK wpfs_wpQueryEASupport( WPFileSystem *somSelf )
{
    (void)somSelf;
    return( NO_ERROR );
}

/* ---- Settings: the File pages (wpsettings.c) ---- */

/* The parent's pages, then File's three: each goes in first, so File's
 * first page is on top, before Window and General; a package (ADR-0165)
 * puts its Package page above them. */
SOM_Scope BOOL SOMLINK wpfs_wpAddSettingsPages( WPFileSystem *somSelf, HWND hwndNotebook )
{
    char name[CCHMAXPATH];
    BOOL  ok = WPFileSystem_parent_WPObject_wpAddSettingsPages( somSelf, hwndNotebook );
    /* The Menu page, when the class has one, below the File pages
     * (Warpine's order: each is inserted first). */
    ok = _wpAddFileMenuPage( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFile3Page( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFile2Page( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFile1Page( somSelf, hwndNotebook ) != 0 && ok;
    if( _wpQueryFilename( somSelf, name, TRUE ) && wrp_wps_is_package( name ) )
        ok = wrp_wps_add_page( (WPObject *)somSelf, hwndNotebook, WRP_PAGE_PACKAGE ) != 0 && ok;
    return( ok );
}

SOM_Scope ULONG SOMLINK wpfs_wpAddFile1Page( WPFileSystem *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_FILE1 ) );
}

SOM_Scope ULONG SOMLINK wpfs_wpAddFile2Page( WPFileSystem *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_FILE2 ) );
}

SOM_Scope ULONG SOMLINK wpfs_wpAddFile3Page( WPFileSystem *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_FILE3 ) );
}

/* A file system object has no Menu page of its own; a data file's is in
 * wpdataf.c (Warpine's choice: the page edits the Open as submenu). */
SOM_Scope ULONG SOMLINK wpfs_wpAddFileMenuPage( WPFileSystem *somSelf, HWND hwndNotebook )
{
    (void)somSelf;
    (void)hwndNotebook;
    return( SETTINGS_PAGE_REMOVED );
}

/* The disk object of the drive its real name is on, found or made in the
 * Drives folder. */
SOM_Scope WPFileSystem *SOMLINK wpfs_wpQueryDisk( WPFileSystem *somSelf )
{
    PSZ       path = WPFileSystemGetData( somSelf )->realName;
    char      letter;
    WPFolder *drives;
    WPObject *disk;
    if( !path || !path[0] || path[1] != ':' ) return( 0 );
    letter = path[0];
    if( letter >= 'a' && letter <= 'z' ) letter = (char)( letter - 32 );
    if( letter < 'A' || letter > 'Z' ) return( 0 );
    drives = _wpclsQueryFolder( _WPObject, "<WP_DRIVES>", FALSE );
    if( !( disk = wrp_wps_disk_object( (ULONG)( letter - 'A' + 1 ), drives ) ) ) return( 0 );
    _wpUnlockObject( disk );
    return( (WPFileSystem *)disk );
}

SOM_Scope BOOL SOMLINK wpfs_wpRefresh( WPFileSystem *somSelf, ULONG ulView, PVOID pReserved )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char              title[WP_MAX_TITLE];
    (void)ulView;
    (void)pReserved;
    if( !query_status( _realName, &(FILESTATUS3){ 0 } ) ) return( FALSE );
    /* The types read again, the old ones retired only when they changed
     * (a refresh comes often; records may point at them). */
    if( _types ) {
        char *now = read_types( _realName );
        if( now && strcmp( now, _types ) == 0 ) SOMFree( now );
        else {
            DosEnterCritSec();
            retire_string( somThis, _types );
            _types = 0;
            DosExitCritSec();
            if( now ) SOMFree( now );
            /* Its Type column and the Include criteria over it (code
             * review of round nine S). */
            _wpCnrRefreshDetails( somSelf );
        }
    }
    file_title( somSelf, title );
    return( WPFileSystem_parent_WPObject_wpSetTitle( somSelf, title ) );
}

/* WPObject's state, then the title the file gives. */
SOM_Scope BOOL SOMLINK wpfs_wpRestoreState( WPFileSystem *somSelf, ULONG ulReserved )
{
    char title[WP_MAX_TITLE];
    if( !WPFileSystem_parent_WPObject_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    file_title( somSelf, title );
    return( WPFileSystem_parent_WPObject_wpSetTitle( somSelf, title ) );
}

/* Whether the file's state is a later Warpine's. */
static BOOL has_newer_state( PSZ path )
{
    ULONG          size = 0;
    unsigned char *rec = wrp_wps_read_ea( path, STATE_EA, &size );
    BOOL           newer = wrp_wps_record_is_newer( rec, size );
    if( rec ) SOMFree( rec );
    return( newer );
}

/* The state record in WARPINE.WPSTATE, the title in .LONGNAME when it is
 * not the file's name. A later Warpine's record stays as it is, and nothing
 * is saved (ADR-0252). */
SOM_Scope BOOL SOMLINK wpfs_wpSaveImmediate( WPFileSystem *somSelf )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    unsigned char    *rec;
    ULONG             size;
    PSZ               title;
    BOOL              ok;
    if( !_realName || has_newer_state( _realName ) || !WPFileSystem_parent_WPObject_wpSaveImmediate( somSelf ) ) return( FALSE );
    if( !( rec = wrp_wps_record_make( somSelf, &size ) ) ) return( FALSE );
    ok = size <= MAX_EA_VALUE && wrp_wps_write_ea( _realName, STATE_EA, rec, size );
    SOMFree( rec );
    title = _wpQueryTitle( somSelf );
    if( ok && strcmp( title, name_title( _realName ) ) != 0 ) {
        size_t        n = strlen( title );
        unsigned char v[4 + WP_MAX_TITLE];
        USHORT        word = EAT_ASCII, len = (USHORT)n;
        memcpy( v, &word, 2 );
        memcpy( v + 2, &len, 2 );
        memcpy( v + 4, title, n );
        ok = wrp_wps_write_ea( _realName, LONGNAME_EA, v, (ULONG)( 4 + n ) );
    } else if( ok ) {
        wrp_wps_write_ea( _realName, LONGNAME_EA, 0, 0 );
    }
    return( ok );
}

/* The file (or empty directory) deleted first, then the object. */
SOM_Scope BOOL SOMLINK wpfs_wpFree( WPFileSystem *somSelf )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    FILESTATUS3       st;
    /* Before the file goes: other threads' locks waited for first. */
    if( !wrp_wps_free_begin( (WPObject *)somSelf ) ) return( FALSE );
    if( _realName && query_status( _realName, &st ) ) {
        APIRET rc = ( st.attrFile & FILE_DIRECTORY ) ? DosDeleteDir( _realName ) : DosDelete( _realName );
        if( rc != NO_ERROR ) {
            wrp_wps_free_abort( (WPObject *)somSelf );
            return( FALSE );
        }
    }
    return( WPFileSystem_parent_WPObject_wpFree( somSelf ) );
}

/* The awake folder of the directory a qualified name is in; NULL for a
 * root, or when that folder is not awake. */
static WPFolder *awake_parent( const char *path )
{
    char         dir[MAX_PATH];
    size_t       n = (size_t)( last_part( path ) - path );
    WPFileSystem *parent;
    if( n < 1 || n >= sizeof( dir ) || n == strlen( path ) ) return( 0 );
    memcpy( dir, path, n );
    /* "C:\X" is in "C:\"; "C:\D\X" is in "C:\D". */
    dir[n > 3 ? n - 1 : n] = '\0';
    parent = awake_for( dir );
    return( parent && _somIsA( parent, _WPFolder ) ? (WPFolder *)parent : 0 );
}

SOM_Scope void SOMLINK wpfs_wpUnInitData( WPFileSystem *somSelf )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    WPFolder         *parent = _realName ? awake_parent( _realName ) : 0;
    PUSEITEM          u;
    /* Out of the containers before the name their details point to goes. */
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, NULL ) ) != NULL ) {
        if( !_wpCnrRemoveObject( somSelf, ( (PRECORDITEM)( u + 1 ) )->hwndCnr ) ) _wpDeleteFromObjUseList( somSelf, u );
    }
    if( parent ) _wpDeleteFromContent( parent, somSelf );
    /* Out of the Trash Bin's list of other drives' trash too (ADR-0192). */
    wrp_wps_trash_forget( (WPObject *)somSelf );
    forget( somSelf );
    if( _realName ) SOMFree( _realName );
    free_retired( somThis );
    if( _types ) SOMFree( _types );
    _realName = _types = 0;
    WPFileSystem_parent_WPObject_wpUnInitData( somSelf );
}

/* The folder of the file's directory, awake or awakened (not locked: the
 * object holds no lock on it); NULL for a root. */
SOM_Scope WPFolder *SOMLINK wpfs_wpQueryFolder( WPFileSystem *somSelf )
{
    PSZ      path = WPFileSystemGetData( somSelf )->realName;
    char     dir[MAX_PATH];
    size_t   n;
    WPObject *folder;
    if( !path ) return( 0 );
    n = (size_t)( last_part( path ) - path );
    if( n < 1 || n >= sizeof( dir ) || n == strlen( path ) ) return( 0 );
    memcpy( dir, path, n );
    dir[n > 3 ? n - 1 : n] = '\0';
    if( !( folder = _wpclsQueryObjectFromPath( _WPFileSystem, dir ) ) ) return( 0 );
    _wpUnlockObject( folder );
    return( _somIsA( folder, _WPFolder ) ? (WPFolder *)folder : 0 );
}

/* ---- M_WPFileSystem ---- */

/* A new object of class cls for the file path: its name kept, listed
 * awake but not ready (mark_ready once restored or set up). When another
 * thread listed one for the path meanwhile, *taken says so and none is
 * made: one file, one object (ADR-0191 rule 8); that one is waited for
 * (wait_awake), not used before it is ready. */
static WPFileSystem *make_object( SOMClass *cls, const char *path, BOOL *taken )
{
    WPFileSystem     *obj = (WPFileSystem *)_somNew( cls );
    WrpFsAwake       *a;
    WPFileSystemData *d;
    if( !obj ) return( 0 );
    d = WPFileSystemGetData( obj );
    a = (WrpFsAwake *)SOMMalloc( sizeof( *a ) );
    d->realName = copy_string( path );
    if( !a || !d->realName ) {
        if( a ) SOMFree( a );
        _somFree( obj );
        return( 0 );
    }
    a->obj = obj;
    a->ready = FALSE;
    a->maker = wrp_wps_this_thread();
    DosEnterCritSec();
    if( !( *taken = awake_for_locked( path ) != 0 ) ) {
        a->next = awake_files;
        awake_files = a;
    }
    DosExitCritSec();
    if( *taken ) {
        /* Never listed: freed as an object no one has seen. */
        SOMFree( a );
        _somFree( obj );
        return( 0 );
    }
    return( obj );
}

/* The class a file's object is of: the one its state names (registered, a
 * WPFileSystem), else WPRootFolder for a drive's root (`path` "X:\"),
 * WPFolder for another directory, WPDataFile for a file. */
static SOMClass *class_for( const char *name, BOOL directory, const char *path )
{
    SOMClass *cls = 0;
    if( name ) cls = wrp_wps_find_class( name );
    if( cls && _somDescendedFrom( cls, _WPFileSystem ) ) return( cls );
    if( directory && path[0] && path[1] == ':' && path[2] == '\\' && !path[3] )
        return( WPRootFolderNewClass( WPRootFolder_MajorVersion, WPRootFolder_MinorVersion ) );
    return( directory ? _WPFolder : _WPDataFile );
}

SOM_Scope WPObject *SOMLINK wpfsM_wpclsQueryObjectFromPath( M_WPFileSystem *somSelf, PSZ pszFQPath )
{
    char                 path[MAX_PATH], name[WP_MAX_TITLE];
    FILESTATUS3          st;
    WPFileSystem        *obj;
    SOMClass            *cls;
    unsigned char       *rec;
    const unsigned char *part = 0;
    ULONG                size = 0, part_len = 0;
    BOOL                 named, taken, busy;
    int                  tries;
    if( !pszFQPath || !*pszFQPath ) return( 0 );
    /* An object ID names a stored object. */
    if( pszFQPath[0] == '<' ) return( _wpclsQueryObject( somSelf, WinQueryObject( pszFQPath ) ) );
    if( DosQueryPathInfo( pszFQPath, FIL_QUERYFULLNAME, path, sizeof( path ) ) != NO_ERROR ) return( 0 );
    /* Twice at most: another thread's object listed while this one was
     * made is waited for, then taken. */
    for( tries = 0; tries < 2; tries++ ) {
        /* Found and locked in one step, once ready: another thread may
         * free it between the two otherwise, or still be restoring it
         * (ADR-0191 rule 8). Locks nest in the critical section. */
        if( ( obj = wait_awake( path, &busy ) ) != 0 ) return( obj );
        if( busy || !query_status( path, &st ) ) return( 0 );
        rec = wrp_wps_read_ea( path, STATE_EA, &size );
        named = rec && wrp_wps_record_parse( rec, size, name, &part, &part_len );
        cls = class_for( named ? name : 0, ( st.attrFile & FILE_DIRECTORY ) != 0, path );
        taken = FALSE;
        obj = cls ? make_object( cls, path, &taken ) : 0;
        if( taken ) {
            if( rec ) SOMFree( rec );
            continue;
        }
        if( obj && ( ( named && !wrp_wps_store_read( obj, part, part_len ) ) || !_wpRestoreState( obj, 0 ) ) ) {
            /* Never ready, never locked by another: freed (a waiter
             * then finds none and makes its own). */
            _somFree( obj );
            obj = 0;
        }
        if( obj ) {
            wrp_wps_set_initialized( obj );
            _wpLockObject( obj );
            mark_ready( obj );
        }
        if( rec ) SOMFree( rec );
        return( obj );
    }
    return( 0 );
}

/* ---- Free names ---- */

static BOOL path_in( WPFolder *Folder, const char *name, char *out );

/* The most numbered names tried for one copy or new file. */
#define MAX_NUMBERED 9999

/* `name` numbered `n` into `out` (cap bytes): "Name (n).ext", the
 * extension (from a last '.' that does not start the name) kept after
 * the number for a file, the number at the end for a directory. FALSE
 * when it does not fit. */
static BOOL numbered_name( const char *name, ULONG n, BOOL dir, char *out, size_t cap )
{
    const char *dot = dir ? 0 : strrchr( name, '.' );
    size_t      base = ( dot && dot != name ) ? (size_t)( dot - name ) : strlen( name );
    int         w = snprintf( out, cap, "%.*s (%lu)%s", (int)base, name, (unsigned long)n, name + base );
    return( w > 0 && (size_t)w < cap );
}

/* A name Folder has no entry for, nor a dropped file on its way: `name` itself, else the first free of
 * "Name (2).ext", "Name (3).ext" ... (numbered_name). The name chosen goes
 * to `chosen` (MAX_PATH), its qualified path to `path` (MAX_PATH); with
 * `sanitize`, the path has the name's unusable characters as '_' (a title
 * made a name). FALSE without a folder, or when nothing free fits. */
BOOL wrp_wps_free_name_in( WPFolder *Folder, const char *name, BOOL dir, BOOL sanitize, char *chosen, char *path )
{
    ULONG n;
    for( n = 1; n <= MAX_NUMBERED; n++ ) {
        char        file[MAX_PATH];
        FILESTATUS3 st;
        if( n == 1 ) {
            if( strlen( name ) >= MAX_PATH ) return( FALSE );
            strcpy( chosen, name );
        } else if( !numbered_name( name, n, dir, chosen, MAX_PATH ) ) return( FALSE );
        strcpy( file, chosen );
        if( sanitize ) wrp_wps_usable_name( file, process_cp() );
        if( !path_in( Folder, file, path ) ) return( FALSE );
        if( !query_status( path, &st ) && !wrp_wps_is_on_its_way( path ) ) return( TRUE );
    }
    return( FALSE );
}

/* A new file (a directory, for a WPFolder class) in Folder, named by the
 * title (its unusable characters as '_'), made as the Reference's
 * wpclsNew makes an object, its state written to its EAs and the object
 * added to the folder's content. A title the folder has a name for is
 * numbered, "Title (2)" (wrp_wps_free_name_in), the title with it. NULL without a
 * folder, or when the file cannot be made or its setup fails (the file
 * goes). */
SOM_Scope WPObject *SOMLINK wpfsM_wpclsNew( M_WPFileSystem *somSelf, PSZ pszTitle, PSZ pszSetupEnv,
                                            WPFolder *Folder, BOOL fLock )
{
    char          path[MAX_PATH], title[MAX_PATH];
    PSZ           given;
    WPFileSystem *obj;
    BOOL          taken = FALSE;
    given = ( pszTitle && *pszTitle ) ? pszTitle : _wpclsQueryTitle( somSelf );
    if( !given || !*given || strlen( given ) >= WP_MAX_TITLE ) return( 0 );
    if( !wrp_wps_free_name_in( Folder, given, _somDescendedFrom( somSelf, _WPFolder ), TRUE, title, path )
        || strlen( title ) >= WP_MAX_TITLE ) return( 0 );
    if( _somDescendedFrom( somSelf, _WPFolder ) ) {
        if( DosCreateDir( path, NULL ) != NO_ERROR ) return( 0 );
    } else {
        HFILE hf;
        ULONG action;
        if( DosOpen( path, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS,
                     OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR )
            return( 0 );
        DosClose( hf );
    }
    if( !( obj = make_object( (SOMClass *)somSelf, path, &taken ) ) ) {
        /* Another thread's object of the file just made: not this one. */
        return( 0 );
    }
    _wpSetTitle( obj, title );
    if( fLock ) _wpLockObject( obj );
    if( !_wpSetupOnce( obj, pszSetupEnv ? pszSetupEnv : (PSZ)"" ) ) {
        _wpFree( obj );
        return( 0 );
    }
    wrp_wps_set_initialized( obj );
    mark_ready( obj );
    _wpSaveImmediate( obj );
    _wpAddToContent( Folder, obj );
    return( obj );
}

/* ---- WPFileSystem: copying and moving ---- */

/* A file or directory moved or renamed from `old` to `new_`: the awake
 * objects at or under it follow it (the host's DosMove has moved the
 * file handles already). */
static void follow_move( const char *old_name, const char *new_ )
{
    char           old[MAX_PATH];
    WrpFsAwake    *a;
    WPFileSystem **moved = 0;
    ULONG          n_moved = 0, max = 0, i;
    strncpy( old, old_name, sizeof( old ) - 1 );
    old[sizeof( old ) - 1] = '\0';
    /* The names change in the critical section; the records, which are
     * PM's, are refreshed after it. */
    DosEnterCritSec();
    for( a = awake_files; a; a = a->next ) max++;
    if( max ) moved = (WPFileSystem **)SOMMalloc( max * sizeof( *moved ) );
    for( a = awake_files; a; a = a->next ) {
        WPFileSystemData *d = WPFileSystemGetData( a->obj );
        if( d->realName && ( same_path( d->realName, old ) || under( d->realName, old ) ) ) {
            size_t rest = strlen( d->realName ) - strlen( old ), n = strlen( new_ );
            char  *name;
            /* A name past MAX_PATH would overflow every buffer that copies
             * it: the object keeps its old one (ADR-0191 rule 8). */
            if( n + rest >= MAX_PATH || !( name = (char *)SOMMalloc( n + rest + 1 ) ) ) continue;
            memcpy( name, new_, n );
            memcpy( name + n, d->realName + strlen( old ), rest + 1 );
            retire_name( d );
            d->realName = name;
            if( moved && n_moved < max ) moved[n_moved++] = a->obj;
        }
    }
    DosExitCritSec();
    /* Their records show the name, which moved. */
    for( i = 0; i < n_moved; i++ ) _wpCnrRefreshDetails( moved[i] );
    if( moved ) SOMFree( moved );
}


/* `dir`'s path with `name` after it, in `out` (MAX_PATH); FALSE when it
 * does not fit. */
static BOOL path_in( WPFolder *Folder, const char *name, char *out )
{
    char   dir[MAX_PATH];
    ULONG  cb = sizeof( dir );
    size_t len, n = strlen( name );
    if( !Folder || !_somIsA( Folder, _WPFolder ) || !_wpQueryRealName( Folder, dir, &cb, TRUE ) ) return( FALSE );
    len = strlen( dir );
    /* A drive's root has the backslash; the last byte of another folder's
     * name may be half a character. */
    if( len == sizeof( "C:\\" ) - 1 && dir[len - 1] == '\\' ) len--;
    if( len + 1 + n >= MAX_PATH ) return( FALSE );
    memcpy( out, dir, len );
    out[len] = '\\';
    memcpy( out + len + 1, name, n + 1 );
    return( TRUE );
}

/* Directory `src` copied to `dst` (which must not exist): its files with
 * DosCopy (their EAs go with them), its directories the same way. */
static BOOL copy_tree( const char *src, const char *dst )
{
    char         from[MAX_PATH], to[MAX_PATH];
    HDIR         hd = HDIR_CREATE;
    FILEFINDBUF3 f;
    ULONG        n = 1;
    BOOL         ok = TRUE;
    if( DosCreateDir( (PSZ)dst, NULL ) != NO_ERROR ) return( FALSE );
    if( snprintf( from, sizeof( from ), "%s\\*", src ) >= (int)sizeof( from ) ) return( FALSE );
    if( DosFindFirst( from, &hd, FILE_DIRECTORY | FILE_HIDDEN | FILE_SYSTEM | FILE_READONLY | FILE_ARCHIVED,
                      &f, sizeof( f ), &n, FIL_STANDARD ) != NO_ERROR ) return( TRUE );
    do {
        if( strcmp( f.achName, "." ) == 0 || strcmp( f.achName, ".." ) == 0 ) continue;
        if( snprintf( from, sizeof( from ), "%s\\%s", src, f.achName ) >= (int)sizeof( from )
            || snprintf( to, sizeof( to ), "%s\\%s", dst, f.achName ) >= (int)sizeof( to ) ) { ok = FALSE; continue; }
        if( f.attrFile & FILE_DIRECTORY ) { if( !copy_tree( from, to ) ) ok = FALSE; }
        else if( DosCopy( from, to, 0 ) != NO_ERROR ) ok = FALSE;
        n = 1;
    } while( DosFindNext( hd, &f, sizeof( f ), &n ) == NO_ERROR );
    DosFindClose( hd );
    return( ok );
}

/* The file copied into Folder under its name (DosCopy: its EAs go with
 * it), or a directory with everything in it (copy_tree), its object given
 * this one's state. A name the folder has is numbered, "Name (2).ext"
 * (wrp_wps_free_name_in). Not a folder into itself. */
SOM_Scope WPObject *SOMLINK wpfs_wpCopyObject( WPFileSystem *somSelf, WPFolder *Folder, BOOL fLock )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char              dest[MAX_PATH], name[MAX_PATH];
    WPObject         *copy;
    if( ( _wpQueryStyle( somSelf ) & OBJSTYLE_NOCOPY ) || !_realName ) return( 0 );
    BOOL              dir = _somIsA( somSelf, _WPFolder );
    if( !wrp_wps_free_name_in( Folder, last_part( _realName ), dir, FALSE, name, dest ) ) return( 0 );
    if( dir ) {
        /* Not into itself: dest's folder is the directory or under it. */
        if( under( dest, _realName ) || !copy_tree( _realName, dest ) ) return( 0 );
    } else if( DosCopy( _realName, dest, 0 ) != NO_ERROR ) return( 0 );
    /* A numbered copy is titled by its name, not the original's
     * .LONGNAME. */
    if( strcmp( name, last_part( _realName ) ) != 0 ) wrp_wps_write_ea( dest, LONGNAME_EA, 0, 0 );
    if( !( copy = _wpclsQueryObjectFromPath( _WPFileSystem, dest ) ) ) return( 0 );
    if( !wrp_wps_copy_state( (WPObject *)somSelf, copy ) ) { _wpUnlockObject( copy ); return( 0 ); }
    _wpAddToContent( Folder, copy );
    if( !fLock ) _wpUnlockObject( copy );
    return( copy );
}

/* `path` starts with directory `dir` and a backslash. */
static BOOL under( const char *path, const char *dir )
{
    size_t n = strlen( dir );
    char   head[MAX_PATH];
    if( strlen( path ) <= n || path[n] != '\\' || n >= sizeof( head ) ) return( FALSE );
    memcpy( head, path, n );
    head[n] = '\0';
    return( same_path( head, dir ) );
}

/* The file (or directory) moved into Folder under its name (DosMove); the
 * awake objects in a moved directory follow it. */
SOM_Scope BOOL SOMLINK wpfs_wpMoveObject( WPFileSystem *somSelf, WPFolder *Folder )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char              dest[MAX_PATH], old[MAX_PATH];
    FILESTATUS3       st;
    if( ( _wpQueryStyle( somSelf ) & OBJSTYLE_NOMOVE ) || !_realName ) return( FALSE );
    if( !path_in( Folder, last_part( _realName ), dest ) ) return( FALSE );
    if( same_path( dest, _realName ) ) return( TRUE );
    if( query_status( dest, &st ) || under( dest, _realName ) ) return( FALSE );
    if( strlen( _realName ) >= sizeof( old ) ) return( FALSE );
    strcpy( old, _realName );
    if( DosMove( old, dest ) != NO_ERROR ) return( FALSE );
    follow_move( old, dest );
    wrp_wps_trash_forget( (WPObject *)somSelf );
    /* Out of every other list (its old folder's among them) and into the
     * new one, in one critical section. */
    wrp_wps_move_content( Folder, (WPObject *)somSelf, FALSE );
    return( TRUE );
}

/* A file as a dragged item: also <DRM_OS2FILE,DRF_UNKNOWN>, its directory
 * (with a trailing backslash) the container name, its name the source
 * name, so that programs taking files (DrgAcceptDroppedFiles) take it. */
SOM_Scope BOOL SOMLINK wpfs_wpFormatDragItem( WPFileSystem *somSelf, PDRAGITEM pdrgItem )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    char              dir[MAX_PATH];
    const char       *name;
    size_t            n;
    if( !WPFileSystem_parent_WPObject_wpFormatDragItem( somSelf, pdrgItem ) ) return( FALSE );
    if( !_realName ) return( TRUE );
    name = last_part( _realName );
    n = (size_t)( name - _realName );
    if( n == 0 || n >= sizeof( dir ) ) return( TRUE );
    memcpy( dir, _realName, n );
    dir[n] = '\0';
    DrgDeleteStrHandle( pdrgItem->hstrRMF );
    DrgDeleteStrHandle( pdrgItem->hstrSourceName );
    pdrgItem->hstrRMF = DrgAddStrHandle( "<DRM_OBJECT,DRF_OBJECT>,<DRM_OS2FILE,DRF_UNKNOWN>" );
    pdrgItem->hstrContainerName = DrgAddStrHandle( dir );
    pdrgItem->hstrSourceName = DrgAddStrHandle( (PSZ)name );
    return( TRUE );
}

/* The file's persistent handle: the one WinQueryObject gives its fully
 * qualified name (kept in the user profile). */
/* The class name, then the real file name (the Reference's form). */
SOM_Scope BOOL SOMLINK wpfs_wpIdentify( WPFileSystem *somSelf, PSZ pszIdentity )
{
    const char *name = last_part( WPFileSystemGetData( somSelf )->realName ? WPFileSystemGetData( somSelf )->realName : "" );
    size_t      n;
    if( !WPFileSystem_parent_WPObject_wpIdentify( somSelf, pszIdentity ) ) return( FALSE );
    n = strlen( pszIdentity );
    if( n + strlen( name ) + 1 > CCHMAXSTRING ) return( FALSE );
    strcpy( pszIdentity + n, name );
    return( TRUE );
}

SOM_Scope HOBJECT SOMLINK wpfs_wpQueryHandle( WPFileSystem *somSelf )
{
    PSZ path = WPFileSystemGetData( somSelf )->realName;
    return( path ? WinQueryObject( path ) : NULLHANDLE );
}

/* ---- WPFileSystem: details ---- */

/* WPFileSystem's details data, after WPObject's: the name, the size, the
 * time of the last write, its types (wpQueryType's) and its attributes as
 * letters (R, H, S, A; Warpine's own, unverified), the text in the data
 * itself (round nine S5). */
#define ATTR_TEXT_MAX 8
typedef struct {
    PSZ   name;
    ULONG size;
    CDATE date;
    CTIME time;
    PSZ   type;
    PSZ   attrs;
    char  attr_text[ATTR_TEXT_MAX];
} WrpFileDetails;
#define FILE_FIELDS 6

/* The Type column's comparison for the Include criteria: equal when one
 * of the object's types matches the criterion (its "*" and "?" patterns,
 * case ignored), so "Type = Plain Text" holds for a file of several
 * types; else ordered as text. */
static LONG EXPENTRY types_compare( PVOID types, PVOID wanted )
{
    const char *p = (const char *)types, *w = (const char *)wanted;
    char        one[WP_MAX_TITLE];
    if( !w ) w = "";
    while( p && *p ) {
        const char *end = strchr( p, '\n' );
        size_t      n = end ? (size_t)( end - p ) : strlen( p );
        if( n < sizeof( one ) ) {
            memcpy( one, p, n );
            one[n] = '\0';
            if( wrp_wps_name_matches( w, one ) ) return( CMP_EQUAL );
        }
        p = end ? end + 1 : NULL;
    }
    if( !*w && !( types && *(const char *)types ) ) return( CMP_EQUAL );
    return( stricmp( types ? (const char *)types : "", w ) < 0 ? CMP_LESS : CMP_GREATER );
}

/* The Reference's plain text printing; wpprfile.c lays it out. */
SOM_Scope BOOL SOMLINK wpfs_wpPrintPlainTextFile( WPFileSystem *somSelf, PPRINTDEST pPrintDest )
{
    char name[CCHMAXPATH];
    if( !pPrintDest || !_wpQueryFilename( somSelf, name, TRUE ) ) return( FALSE );
    return( wrp_wps_print_text( pPrintDest, name, _wpQueryTitle( somSelf ) ) );
}

/* The Reference's metafile printing, over Warpine's metafiles (ADR-0212
 * step 4); wpprfile.c plays it on a page. */
SOM_Scope BOOL SOMLINK wpfs_wpPrintMetaFile( WPFileSystem *somSelf, PPRINTDEST pPrintDest )
{
    char name[CCHMAXPATH];
    if( !pPrintDest || !_wpQueryFilename( somSelf, name, TRUE ) ) return( FALSE );
    return( wrp_wps_print_metafile( pPrintDest, name, _wpQueryTitle( somSelf ) ) );
}

SOM_Scope ULONG SOMLINK wpfsM_wpclsQueryDetailsInfo( M_WPFileSystem *somSelf, PCLASSFIELDINFO *ppClassFieldInfo,
                                                     PULONG pSize )
{
    ULONG n;
    static const struct { ULONG fl; PSZ title; ULONG off, len; } cols[FILE_FIELDS] = {
        { CFA_STRING, "Name", offsetof( WrpFileDetails, name ), sizeof( PSZ ) },
        { CFA_ULONG | CFA_RIGHT, "Size", offsetof( WrpFileDetails, size ), sizeof( ULONG ) },
        { CFA_DATE, "Last write date", offsetof( WrpFileDetails, date ), sizeof( CDATE ) },
        { CFA_TIME, "Last write time", offsetof( WrpFileDetails, time ), sizeof( CTIME ) },
        { CFA_STRING, "Type", offsetof( WrpFileDetails, type ), sizeof( PSZ ) },
        { CFA_STRING, "Attributes", offsetof( WrpFileDetails, attrs ), sizeof( PSZ ) },
    };
    WrpThreadFields *t = wrp_wps_thread_fields();
    PCLASSFIELDINFO  file_fields = t ? t->file : NULL;
    int i;
    /* The parent's columns, then these: this thread's copy (round nine
     * S2), linked anew. */
    n = M_WPFileSystem_parent_M_WPObject_wpclsQueryDetailsInfo( somSelf, ppClassFieldInfo, pSize );
    if( !file_fields ) return( n );
    for( i = 0; i < FILE_FIELDS; i++ ) {
        memset( &file_fields[i], 0, sizeof( file_fields[i] ) );
        file_fields[i].cb = sizeof( CLASSFIELDINFO );
        file_fields[i].flData = cols[i].fl | CFA_HORZSEPARATOR | CFA_SEPARATOR;
        file_fields[i].flTitle = CFA_LEFT;
        file_fields[i].pTitleData = cols[i].title;
        file_fields[i].offFieldData = cols[i].off;
        file_fields[i].ulLenFieldData = cols[i].len;
        file_fields[i].pNextFieldInfo = i < FILE_FIELDS - 1 ? &file_fields[i + 1] : NULL;
        if( cols[i].off == offsetof( WrpFileDetails, type ) )
            file_fields[i].pfnCompare = (PFNCOMPARE)(void ( * )( void ))types_compare;
    }
    wrp_wps_append_fields( ppClassFieldInfo, &file_fields[0], &file_fields[FILE_FIELDS - 1] );
    if( pSize ) *pSize += sizeof( WrpFileDetails );
    return( n + FILE_FIELDS );
}

SOM_Scope BOOL SOMLINK wpfs_wpQueryDetailsData( WPFileSystem *somSelf, PVOID *ppDetailsData, PULONG pcp )
{
    WPFileSystemData *somThis = WPFileSystemGetData( somSelf );
    if( !WPFileSystem_parent_WPObject_wpQueryDetailsData( somSelf, ppDetailsData, pcp ) ) return( FALSE );
    if( ppDetailsData && *ppDetailsData ) {
        WrpFileDetails d;
        FILESTATUS3    st;
        memset( &d, 0, sizeof( d ) );
        d.name = _realName ? (PSZ)last_part( _realName ) : NULL;
        if( _realName && query_status( _realName, &st ) ) {
            d.size = st.cbFile;
            d.date.day = (UCHAR)st.fdateLastWrite.day;
            d.date.month = (UCHAR)st.fdateLastWrite.month;
            d.date.year = (USHORT)( st.fdateLastWrite.year + 1980 );
            d.time.hours = (UCHAR)st.ftimeLastWrite.hours;
            d.time.minutes = (UCHAR)st.ftimeLastWrite.minutes;
            d.time.seconds = (UCHAR)( st.ftimeLastWrite.twosecs * 2 );
            {
                static const struct { ULONG bit; char letter; } letters[] = {
                    { FILE_READONLY, 'R' }, { FILE_HIDDEN, 'H' }, { FILE_SYSTEM, 'S' }, { FILE_ARCHIVED, 'A' },
                };
                int k, at = 0;
                for( k = 0; k < 4; k++ ) if( st.attrFile & letters[k].bit ) d.attr_text[at++] = letters[k].letter;
            }
        }
        d.type = _wpQueryType( somSelf );
        memcpy( *ppDetailsData, &d, sizeof( d ) );
        /* The attributes' text where the data is written. */
        ( (WrpFileDetails *)*ppDetailsData )->attrs = ( (WrpFileDetails *)*ppDetailsData )->attr_text;
        *ppDetailsData = (PBYTE)*ppDetailsData + sizeof( d );
    }
    if( pcp ) *pcp += sizeof( WrpFileDetails );
    return( TRUE );
}
