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
 * - Its own associations (the Reference's "a program added to the menu
 *   page", *pulHowMatched 0): the programs its Settings notebook's Menu
 *   page lists, kept by handle with its state (class WPDataFile, key
 *   WRP_WPS_KEY_MENU, a comma-separated list of hexadecimal handles;
 *   Warpine's own). wpQueryAssociatedProgram gives the first of them that
 *   is still a program, before any match by type or filter, and Open as
 *   lists them first (unverified).
 * - wpQueryAssociatedProgram then looks through the program objects kept in
 *   the user profile: one whose association types (ASSOCTYPE) hold one of
 *   the file's types (its .TYPE, else pszDefaultType: -1 the system
 *   default "Plain Text", NULL none) is matched by type (2); else one whose
 *   name filters (ASSOCFILTER, "*" and "?" wildcards, case ignored) match
 *   the file's name is matched by name (1). Types before filters, the
 *   lowest handle first among equals, are Warpine's order (unverified).
 *   The program is returned awake and unlocked.
 * - Its pop-up menu has an "Open as" submenu after Open listing every
 *   associated program by title (types' matches first, then filters'; at
 *   most WPMENUID_OPENAS_MAX); choosing one starts it with the file. The
 *   submenu and its IDs are Warpine's own (unverified).
 * - Its associated program's icon (wpQueryAssociatedFileIcon) is its own
 *   where neither its type nor its extension has one in the library
 *   (wpSetAssociatedFileIcon, looked for at the first wpQueryIcon that
 *   needs it and again when its name, type or default view changes; the
 *   program's icon as it was then: Warpine's own, unverified).
 * - Its contents as shared memory (wpQueryPointerFromContents /
 *   wpSetContentsFromPointer: a ULONG length, then the bytes, at most
 *   CONTENTS_MAX), and from the clipboard's text (wpRenderFromClipboard,
 *   CF_TEXT and CF_DSPTEXT only); a write keeps the file's extended
 *   attributes. wpQueryHandleFromContents / wpSetContentsFromHandle are
 *   abstract, as the Reference says (round nine S3).
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "wpdataf.ih"
#include "wppgm.h"
#include "wpsint.h"

/* *pulHowMatched (the Reference). */
#define ASSOC_BY_MENU   0
#define ASSOC_BY_FILTER 1
#define ASSOC_BY_TYPE   2
/* The system default type a file without one has (pszDefaultType -1). */
#define DEFAULT_TYPE    "Plain Text"
/* The most stored objects' keys read at once. */
#define KEYS_MAX        65536
/* The largest file wpQueryPointerFromContents gives, and the most bytes
 * wpSetContentsFromPointer / wpRenderFromClipboard write (Warpine's own,
 * unverified: the session's shared memory is 32 MB). */
#define CONTENTS_MAX    ( 4UL * 1024 * 1024 )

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

BOOL wrp_wps_name_matches( const char *patterns, const char *name )
{
    return( name && list_find( patterns, ',', wild_match, name, NULL, 0 ) );
}

/* ---- Its own associations: the Menu page's programs ---- */

/* The class and key they are saved under. */
#define MENU_CLASS      "WPDataFile"
/* "0x" and 8 digits a handle, a comma between. */
#define MENU_TEXT       ( WPMENUID_OPENAS_MAX * 11 + 1 )

ULONG wrp_wps_menu_programs( WPObject *file, HOBJECT *out )
{
    char        text[MENU_TEXT];
    ULONG       cb = sizeof( text ), n = 0;
    const char *at = text;
    if( !file || !_wpRestoreString( file, MENU_CLASS, WRP_WPS_KEY_MENU, text, &cb ) || cb == 0 ) return( 0 );
    text[sizeof( text ) - 1] = '\0';
    /* Each item "0x" and at most 8 hexadecimal digits; a malformed one
     * (the EA is the file's, which anything may write) is skipped. */
    while( *at && n < WPMENUID_OPENAS_MAX ) {
        HOBJECT h = 0;
        int     digits = 0, bad = 0;
        if( at[0] == '0' && ( at[1] == 'x' || at[1] == 'X' ) ) at += 2;
        for( ; *at && *at != ','; at++ ) {
            int v = *at >= '0' && *at <= '9' ? *at - '0' : *at >= 'A' && *at <= 'F' ? *at - 'A' + 10
                  : *at >= 'a' && *at <= 'f' ? *at - 'a' + 10 : -1;
            if( v < 0 || ++digits > 8 ) bad = 1;
            else h = h * 16 + (HOBJECT)v;
        }
        if( !bad && h ) out[n++] = h;
        if( *at == ',' ) at++;
    }
    return( n );
}

BOOL wrp_wps_set_menu_programs( WPObject *file, const HOBJECT *h, ULONG n )
{
    char  text[MENU_TEXT];
    ULONG i, len = 0;
    text[0] = '\0';
    if( !file || n > WPMENUID_OPENAS_MAX ) return( FALSE );
    for( i = 0; i < n; i++ ) len += (ULONG)sprintf( text + len, "%s0x%08X", i ? "," : "", (unsigned)h[i] );
    return( _wpSaveString( file, MENU_CLASS, WRP_WPS_KEY_MENU, text ) && _wpSaveImmediate( file ) );
}

struct all_programs {
    HOBJECT *handles;
    char ( *titles )[WRP_WPS_TITLE_SHOWN];
    ULONG    max, n;
};

/* Each program's handle and title, asked while each_program holds it
 * locked. */
static BOOL any_program( WPObject *prog, void *arg )
{
    struct all_programs *l = (struct all_programs *)arg;
    PSZ                  title;
    if( l->n >= l->max ) return( TRUE );
    title = wrp_wps_shown_title( prog );
    l->handles[l->n] = _wpQueryHandle( prog );
    snprintf( l->titles[l->n], WRP_WPS_TITLE_SHOWN, "%s", title ? title : "" );
    if( l->handles[l->n] ) l->n++;
    return( FALSE );
}

ULONG wrp_wps_all_programs( HOBJECT *handles, char ( *titles )[WRP_WPS_TITLE_SHOWN], ULONG max )
{
    struct all_programs l;
    WPObject           *last;
    l.handles = handles;
    l.titles = titles;
    l.max = max;
    l.n = 0;
    /* TRUE ends the walk with that one locked: let go of it. */
    if( ( last = each_program( any_program, &l ) ) != NULL ) _wpUnlockObject( last );
    return( l.n );
}

/* The first of the file's own associations that is still a program,
 * locked; NULL when none. */
static WPObject *menu_program( WPDataFile *somSelf )
{
    HOBJECT h[WPMENUID_OPENAS_MAX];
    ULONG   n = wrp_wps_menu_programs( (WPObject *)somSelf, h ), i;
    for( i = 0; i < n; i++ ) {
        WPObject *prog = _wpclsQueryObject( _WPObject, h[i] );
        if( prog && _somIsA( prog, _WPProgram ) ) return( prog );
        if( prog ) _wpUnlockObject( prog );
    }
    return( NULL );
}

/* The programs associated with a file, collected in order. */
struct assoc_list {
    struct assoc_search s;
    BOOL ( *match )( WPObject *, void * );
    WPObject *progs[WPMENUID_OPENAS_MAX];
    ULONG     n;
};

static BOOL collect( WPObject *prog, void *arg )
{
    struct assoc_list *l = (struct assoc_list *)arg;
    ULONG              i;
    if( l->n >= WPMENUID_OPENAS_MAX || !l->match( prog, &l->s ) ) return( FALSE );
    for( i = 0; i < l->n; i++ ) if( l->progs[i] == prog ) return( FALSE );
    l->progs[l->n++] = prog;
    return( FALSE );
}

/* Every program associated with the file (awake, unlocked): by type,
 * then by name filter; their count. */
static ULONG associated_programs( WPDataFile *somSelf, WPObject **out )
{
    struct assoc_list l;
    char              name[CCHMAXPATH], match[CCHMAXPATH];
    PSZ               types = _wpQueryType( (WPFileSystem *)somSelf );
    ULONG             i;
    if( !_wpQueryFilename( (WPFileSystem *)somSelf, name, FALSE ) ) return( 0 );
    memset( &l, 0, sizeof( l ) );
    l.s.types = types && *types ? types : (PSZ)DEFAULT_TYPE;
    l.s.name = name;
    l.s.match = match;
    l.s.cb = sizeof( match );
    /* Its own first, in their order (one gone, or no program, left out). */
    {
        HOBJECT h[WPMENUID_OPENAS_MAX];
        ULONG   n = wrp_wps_menu_programs( (WPObject *)somSelf, h ), k, j;
        for( k = 0; k < n && l.n < WPMENUID_OPENAS_MAX; k++ ) {
            WPObject *prog = _wpclsQueryObject( _WPObject, h[k] );
            BOOL      have = FALSE;
            if( !prog ) continue;
            for( j = 0; j < l.n; j++ ) have = have || l.progs[j] == prog;
            if( _somIsA( prog, _WPProgram ) && !have ) l.progs[l.n++] = prog;
            _wpUnlockObject( prog );
        }
    }
    l.match = program_by_type;
    each_program( collect, &l );
    l.match = program_by_filter;
    each_program( collect, &l );
    for( i = 0; i < l.n; i++ ) out[i] = l.progs[i];
    return( l.n );
}

/* The Open as submenu's programs, by handle, as it was built: the
 * associations may change while the menu is open, so a choice is not
 * looked up again by its place (code review 2026-12-12). */
static HOBJECT openas_handles[WPMENUID_OPENAS_MAX];
static ULONG   openas_count;
/* The serial of the data file it was built for: a choice from another
 * file's menu, built since on another thread, starts nothing rather than
 * that file's program (code review 2026-12-12). */
static ULONG   openas_owner;

/* The Open as submenu after Open: the associated programs by title. */
SOM_Scope BOOL SOMLINK wpdf_wpModifyPopupMenu( WPDataFile *somSelf, HWND hwndMenu, HWND hwndCnr, ULONG iPosition )
{
    WPObject *progs[WPMENUID_OPENAS_MAX];
    ULONG     n, i;
    HWND      sub;
    MENUITEM  mi;
    if( !WPDataFile_parent_WPFileSystem_wpModifyPopupMenu( somSelf, hwndMenu, hwndCnr, iPosition ) ) return( FALSE );
    if( !( n = associated_programs( somSelf, progs ) ) || !( sub = WinCreateMenu( hwndMenu, NULL ) ) ) return( TRUE );
    /* Each program locked while it is asked for its handle and title (they
     * come unlocked: another thread may free one meanwhile); one already
     * gone is left out. */
    {
        WPObject *live[WPMENUID_OPENAS_MAX];
        HOBJECT   handles[WPMENUID_OPENAS_MAX];
        ULONG     k = 0, owner = wrp_wps_serial( somSelf );
        for( i = 0; i < n; i++ ) if( wrp_wps_lock_if_awake( progs[i] ) ) live[k++] = progs[i];
        n = k;
        /* No method in the critical section: the handles are asked first. */
        for( i = 0; i < n; i++ ) handles[i] = _wpQueryHandle( live[i] );
        DosEnterCritSec();
        for( i = 0; i < n; i++ ) openas_handles[i] = handles[i];
        openas_count = n;
        openas_owner = owner;
        DosExitCritSec();
        for( i = 0; i < n; i++ ) {
            memset( &mi, 0, sizeof( mi ) );
            mi.iPosition = MIT_END;
            mi.afStyle = MIS_TEXT;
            mi.id = (USHORT)( WPMENUID_OPENAS_FIRST + i );
            WinSendMsg( sub, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( wrp_wps_shown_title( live[i] ) ) );
            _wpUnlockObject( live[i] );
        }
    }
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = (SHORT)SHORT1FROMMR( WinSendMsg( hwndMenu, MM_ITEMPOSITIONFROMID, MPFROM2SHORT( WPMENUID_OPEN, FALSE ), 0 ) ) + 1;
    mi.afStyle = MIS_TEXT | MIS_SUBMENU;
    mi.id = WPMENUID_OPENAS;
    mi.hwndSubMenu = sub;
    WinSendMsg( hwndMenu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "Open ~as" ) ) );
    return( TRUE );
}

/* An Open as item: its program started with the file. */
SOM_Scope BOOL SOMLINK wpdf_wpMenuItemSelected( WPDataFile *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    WPObject *prog;
    char      file[CCHMAXPATH];
    HOBJECT   h = NULLHANDLE;
    BOOL      ok;
    if( ulMenuId < WPMENUID_OPENAS_FIRST || ulMenuId >= WPMENUID_OPENAS_FIRST + WPMENUID_OPENAS_MAX )
        return( WPDataFile_parent_WPFileSystem_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
    {
        ULONG me = wrp_wps_serial( somSelf );
        DosEnterCritSec();
        if( ulMenuId - WPMENUID_OPENAS_FIRST < openas_count && openas_owner && openas_owner == me )
            h = openas_handles[ulMenuId - WPMENUID_OPENAS_FIRST];
        DosExitCritSec();
    }
    /* The program the item was made for, locked while it starts. */
    if( !h || !( prog = _wpclsQueryObject( _WPObject, h ) ) ) return( FALSE );
    ok = _wpQueryFilename( (WPFileSystem *)somSelf, file, TRUE ) && wrp_wps_start_with_file( prog, file ) != NULLHANDLE;
    _wpUnlockObject( prog );
    return( ok );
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
    if( ( prog = menu_program( somSelf ) ) != NULL ) {
        /* "If pulHowMatched is 0, the first byte is set to NULL." */
        if( pulHowMatched ) *pulHowMatched = ASSOC_BY_MENU;
        if( pszMatchString && cbMatchString ) pszMatchString[0] = '\0';
    } else if( ( prog = each_program( program_by_type, &s ) ) != NULL ) {
        if( pulHowMatched ) *pulHowMatched = ASSOC_BY_TYPE;
    } else if( ( prog = each_program( program_by_filter, &s ) ) != NULL ) {
        if( pulHowMatched ) *pulHowMatched = ASSOC_BY_FILTER;
    } else {
        return( NULL );
    }
    _wpUnlockObject( prog );
    return( prog );
}

/* The Menu page: the programs added to its Open as submenu. */
SOM_Scope ULONG SOMLINK wpdf_wpAddFileMenuPage( WPDataFile *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( (WPObject *)somSelf, hwndNotebook, WRP_PAGE_MENU ) );
}

/* The program associated with file `name` by its name alone (ASSOCFILTER,
 * as wpQueryAssociatedProgram's second search), whatever .TYPE the file
 * holds: the Workplace Shell process opens a package's file so (ADR-0167
 * step 3), as the package could have set the type. Awake, unlocked;
 * NULL when none. Exported from WPSCLS.DLL for WPSHELL (Warpine's own). */
WPObject *wrp_wps_program_by_name( const char *name )
{
    struct assoc_search s;
    char                match[CCHMAXPATH];
    WPObject           *prog;
    const char         *base = strrchr( name, '\\' );
    s.types = NULL;
    s.name = base ? base + 1 : name;
    s.match = match;
    s.cb = sizeof( match );
    if( ( prog = each_program( program_by_filter, &s ) ) != NULL ) _wpUnlockObject( prog );
    return( prog );
}

ULONG wrp_wps_programs_by_name( const char *name, WPObject **out )
{
    struct assoc_list l;
    char              match[CCHMAXPATH];
    const char       *base = strrchr( name, '\\' );
    ULONG             i;
    l.s.types = NULL;
    l.s.name = base ? base + 1 : name;
    l.s.match = match;
    l.s.cb = sizeof( match );
    l.match = program_by_filter;
    l.n = 0;
    each_program( collect, &l );
    for( i = 0; i < l.n; i++ ) out[i] = l.progs[i];
    return( l.n );
}

/* OPEN_RUNNING: the associated program started with the file; without
 * one, the Settings notebook. A package (.WAP, ADR-0165) runs itself. */
/* Its own icon; a package's, from its manifest (ADR-0165); a program's own
 * (its first icon resource); else its type's from the library (ADR-0164):
 * by its .TYPE's first predefined type, else by its extension; else its
 * class's. */
SOM_Scope HPOINTER SOMLINK wpdf_wpQueryIcon( WPDataFile *somSelf )
{
    char        name[CCHMAXPATH];
    const char *icon;
    HPOINTER    own = wrp_wps_own_icon( (WPObject *)somSelf );
    if( own ) return( own );
    /* A package: the icon its manifest names (ADR-0165). */
    if( _wpQueryFilename( (WPFileSystem *)somSelf, name, TRUE ) && ( own = wrp_wps_package_icon( name ) ) != NULLHANDLE )
        return( own );
    /* A program: its own icon, when it has one. */
    if( _wpQueryFilename( (WPFileSystem *)somSelf, name, TRUE ) && ( own = wrp_wps_program_icon( name ) ) != NULLHANDLE )
        return( own );
    if( ( icon = wrp_wps_type_icon_name( _wpQueryType( (WPFileSystem *)somSelf ) ) ) != NULL )
        return( wrp_wps_library_icon( icon, SPTR_FILE ) );
    if( _wpQueryFilename( (WPFileSystem *)somSelf, name, FALSE ) && ( icon = wrp_wps_file_icon_name( name ) ) != NULL )
        return( wrp_wps_library_icon( icon, SPTR_FILE ) );
    /* Else its associated program's (wpSetAssociatedFileIcon, once). */
    if( !WPDataFileGetData( somSelf )->assocKnown ) _wpSetAssociatedFileIcon( somSelf );
    if( !wrp_wps_own_icon( (WPObject *)somSelf ) && ( own = WPDataFileGetData( somSelf )->assocIcon ) != NULLHANDLE )
        return( own );
    return( WPDataFile_parent_WPFileSystem_wpQueryIcon( somSelf ) );
}

SOM_Scope HPOINTER SOMLINK wpdf_wpQueryAssociatedFileIcon( WPDataFile *somSelf )
{
    char      match[CCHMAXPATH];
    ULONG     how;
    WPObject *prog = _wpQueryAssociatedProgram( somSelf, _wpQueryDefaultView( somSelf ), &how, match, sizeof( match ), (PSZ)-1 );
    return( prog ? _wpQueryIcon( prog ) : NULLHANDLE );
}

SOM_Scope void SOMLINK wpdf_wpSetAssociatedFileIcon( WPDataFile *somSelf )
{
    WPDataFileData *somThis = WPDataFileGetData( somSelf );
    _assocKnown = TRUE;
    _assocIcon = _wpQueryAssociatedFileIcon( somSelf );
}

/* Its associations changed: an icon looked for is looked for again, and
 * its records redrawn when it changed; one not looked for yet waits for
 * the first wpQueryIcon that needs it. Not for a file with its own icon
 * (the Reference). */
static void associations_changed( WPDataFile *somSelf )
{
    WPDataFileData *somThis = WPDataFileGetData( somSelf );
    HPOINTER        was = _assocIcon;
    if( !_assocKnown || wrp_wps_own_icon( (WPObject *)somSelf ) ) { _assocKnown = FALSE; return; }
    _wpSetAssociatedFileIcon( somSelf );
    if( _assocIcon != was ) _wpCnrRefreshDetails( somSelf );
}

SOM_Scope BOOL SOMLINK wpdf_wpSetRealName( WPDataFile *somSelf, PSZ pszName )
{
    BOOL ok = WPDataFile_parent_WPFileSystem_wpSetRealName( somSelf, pszName );
    if( ok ) associations_changed( somSelf );
    return( ok );
}

SOM_Scope BOOL SOMLINK wpdf_wpSetType( WPDataFile *somSelf, PSZ pszTypes, PFEA2LIST pfeal )
{
    BOOL ok = WPDataFile_parent_WPFileSystem_wpSetType( somSelf, pszTypes, pfeal );
    if( ok ) associations_changed( somSelf );
    return( ok );
}

SOM_Scope BOOL SOMLINK wpdf_wpSetDefaultView( WPDataFile *somSelf, ULONG ulView )
{
    BOOL ok = WPDataFile_parent_WPFileSystem_wpSetDefaultView( somSelf, ulView );
    if( ok ) associations_changed( somSelf );
    return( ok );
}

/* A metafile's type, and the extension of a file without types that is
 * taken for one. */
#define METAFILE_TYPE      "Metafile"
#define METAFILE_EXTENSION ".MET"

/* Plain text: its types hold "Plain Text", or it has none (the system's
 * default type, as wpQueryAssociatedProgram's -1). */
static BOOL plain_text( WPDataFile *somSelf )
{
    PSZ         types = _wpQueryType( (WPFileSystem *)somSelf );
    const char *p = types;
    size_t      n = strlen( DEFAULT_TYPE );
    if( !types || !*types ) return( TRUE );
    while( p && *p ) {
        const char *end = strchr( p, '\n' );
        size_t      len = end ? (size_t)( end - p ) : strlen( p );
        if( len == n && memcmp( p, DEFAULT_TYPE, n ) == 0 ) return( TRUE );
        p = end ? end + 1 : NULL;
    }
    return( FALSE );
}

/* A metafile: its types hold "Metafile", or it has none and its name
 * ends in ".MET" (Warpine's own rule; whether it is one of Warpine's is
 * found when it is loaded). */
static BOOL metafile( WPDataFile *somSelf )
{
    PSZ         types = _wpQueryType( (WPFileSystem *)somSelf );
    const char *p = types;
    size_t      n = strlen( METAFILE_TYPE );
    char        name[CCHMAXPATH];
    size_t      len;
    while( p && *p ) {
        const char *end = strchr( p, '\n' );
        len = end ? (size_t)( end - p ) : strlen( p );
        if( len == n && memcmp( p, METAFILE_TYPE, n ) == 0 ) return( TRUE );
        p = end ? end + 1 : NULL;
    }
    if( types && *types ) return( FALSE );
    if( !_wpQueryFilename( (WPFileSystem *)somSelf, name, FALSE ) ) return( FALSE );
    len = strlen( name );
    return( len > 4 && stricmp( name + len - 4, METAFILE_EXTENSION ) == 0 );
}

/* Print for a plain text file (round nine S4) and for a metafile
 * (ADR-0212 step 4); files of other types have no printing of their own
 * yet. */
SOM_Scope ULONG SOMLINK wpdf_wpFilterPopupMenu( WPDataFile *somSelf, ULONG ulFlags, HWND hwndCnr, BOOL fMultiSelect )
{
    if( metafile( somSelf ) || plain_text( somSelf ) ) ulFlags |= CTXT_PRINT;
    return( WPDataFile_parent_WPFileSystem_wpFilterPopupMenu( somSelf, ulFlags, hwndCnr, fMultiSelect ) );
}

SOM_Scope BOOL SOMLINK wpdf_wpPrintObject( WPDataFile *somSelf, PPRINTDEST pPrintDest, ULONG ulReserved )
{
    (void)ulReserved;
    if( metafile( somSelf ) ) return( _wpPrintMetaFile( (WPFileSystem *)somSelf, pPrintDest ) );
    if( !plain_text( somSelf ) ) return( FALSE );
    return( _wpPrintPlainTextFile( (WPFileSystem *)somSelf, pPrintDest ) );
}

/* Abstract (the Reference): for classes of files with a system handle
 * type (bitmaps, icons) to override. */
SOM_Scope LHANDLE SOMLINK wpdf_wpQueryHandleFromContents( WPDataFile *somSelf )
{
    (void)somSelf;
    return( NULLHANDLE );
}

SOM_Scope BOOL SOMLINK wpdf_wpSetContentsFromHandle( WPDataFile *somSelf, LHANDLE handle )
{
    (void)somSelf;
    (void)handle;
    return( FALSE );
}

SOM_Scope PVOID SOMLINK wpdf_wpQueryPointerFromContents( WPDataFile *somSelf )
{
    char        name[CCHMAXPATH];
    HFILE       h;
    ULONG       action, got = 0;
    FILESTATUS3 fs;
    PVOID       mem = NULL;
    if( !_wpQueryFilename( (WPFileSystem *)somSelf, name, TRUE ) ) return( NULL );
    if( DosOpen( name, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, NULL ) != NO_ERROR )
        return( NULL );
    if( DosQueryFileInfo( h, FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR && fs.cbFile <= CONTENTS_MAX
        && DosAllocSharedMem( &mem, NULL, sizeof( ULONG ) + fs.cbFile, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE )
               == NO_ERROR ) {
        if( DosRead( h, (PBYTE)mem + sizeof( ULONG ), fs.cbFile, &got ) == NO_ERROR && got == fs.cbFile ) {
            *(PULONG)mem = got;
        } else {
            DosFreeMem( mem );
            mem = NULL;
        }
    }
    DosClose( h );
    return( mem );
}

/* The file's contents replaced by `len` bytes at `data`, its extended
 * attributes kept (the file is rewritten, not replaced). */
static BOOL write_contents( WPDataFile *somSelf, const void *data, ULONG len )
{
    char  name[CCHMAXPATH];
    HFILE h;
    ULONG action, wrote = 0;
    BOOL  ok;
    if( len > CONTENTS_MAX || !_wpQueryFilename( (WPFileSystem *)somSelf, name, TRUE ) ) return( FALSE );
    if( DosOpen( name, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL ) != NO_ERROR )
        return( FALSE );
    ok = DosSetFileSize( h, 0 ) == NO_ERROR && ( !len || ( DosWrite( h, (PVOID)data, len, &wrote ) == NO_ERROR && wrote == len ) );
    DosClose( h );
    if( ok ) _wpCnrRefreshDetails( somSelf );
    return( ok );
}

SOM_Scope BOOL SOMLINK wpdf_wpSetContentsFromPointer( WPDataFile *somSelf, PVOID pData )
{
    ULONG size = sizeof( ULONG ) + CONTENTS_MAX, flags = 0, len;
    /* The length and the bytes it counts in committed, readable memory
     * (DosQueryMem: the region's size from pData). */
    if( !pData || DosQueryMem( pData, &size, &flags ) != NO_ERROR || size < sizeof( ULONG )
        || ( flags & ( PAG_COMMIT | PAG_READ ) ) != ( PAG_COMMIT | PAG_READ ) )
        return( FALSE );
    len = *(PULONG)pData;
    if( len > size - sizeof( ULONG ) ) return( FALSE );
    return( write_contents( somSelf, (PBYTE)pData + sizeof( ULONG ), len ) );
}

SOM_Scope BOOL SOMLINK wpdf_wpRenderFromClipboard( WPDataFile *somSelf, ULONG aRenderAs )
{
    HAB         hab = WinQueryAnchorBlock( HWND_DESKTOP );
    const char *text;
    BOOL        ok = FALSE;
    /* Text alone: other formats' data have no length a file could take
     * (Warpine's own, unverified). */
    if( aRenderAs != CF_TEXT && aRenderAs != CF_DSPTEXT ) return( FALSE );
    if( !WinOpenClipbrd( hab ) ) return( FALSE );
    if( ( text = (const char *)(ULONG_PTR)WinQueryClipbrdData( hab, aRenderAs ) ) != NULL ) {
        /* Up to its NUL within its committed memory (code review of round
         * nine S: a text without one was read past its block). */
        ULONG size = CONTENTS_MAX + 1, flags = 0;
        if( DosQueryMem( (PVOID)text, &size, &flags ) == NO_ERROR
            && ( flags & ( PAG_COMMIT | PAG_READ ) ) == ( PAG_COMMIT | PAG_READ ) ) {
            ULONG len = (ULONG)strnlen( text, size );
            if( len < size ) ok = write_contents( somSelf, text, len );
        }
    }
    WinCloseClipbrd( hab );
    return( ok );
}

SOM_Scope HWND SOMLINK wpdf_wpOpen( WPDataFile *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    char      file[CCHMAXPATH], match[CCHMAXPATH];
    ULONG     how;
    WPObject *prog;
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_RUNNING ) return( WPDataFile_parent_WPFileSystem_wpOpen( somSelf, hwndCnr, ulView, param ) );
    /* A package runs its own program (ADR-0165). */
    if( _wpQueryFilename( (WPFileSystem *)somSelf, file, TRUE ) && wrp_wps_is_package( file ) )
        return( (HWND)wrp_wps_start_package( file ) );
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
