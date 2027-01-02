/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpobject.c - WPObject and M_WPObject, the root Workplace object class
 * and its metaclass (ADR-0129), from the Workplace Shell Programming
 * Reference's descriptions; the code is Warpine's own.
 *
 * - An object is initialized (wpInitData) from somDefaultInit and
 *   uninitialized (wpUnInitData) from somDestruct, through Warpine's
 *   initializer protocol, so each runs once whichever class's somNew made
 *   it.
 * - wpSaveString / Long / Data keep what they are given with the object,
 *   by class name and key, for wpRestoreString / Long / Data; a storage
 *   class (WPAbstract) writes them to the user profile. WPObject's own
 *   wpSaveState saves its title, style, default view and object ID; its
 *   setters call wpSaveDeferred once the object is initialized.
 * - The awake objects with a handle are listed (wpsint.h), for
 *   wpclsQueryObject.
 * - wpAllocMem's blocks are listed with the object and freed with it.
 * - wpDelete asks wpConfirmDelete, which refuses for OBJSTYLE_NODELETE;
 *   there is no confirmation dialog yet.
 * - Views (ADR-0129 addendum): the in-use list holds the caller's USEITEMs
 *   (a view's USAGE_OPENVIEW, a container's USAGE_RECORD); wpViewObject
 *   switches to an open view unless concurrent views are on, wpClose sends
 *   WM_CLOSE to each, and open views give the object's records in-use
 *   emphasis (CRA_INUSE).
 * - Icons: the object's own (wpSetIcon), else its class's (wpclsQueryIcon,
 *   the system's file icon); with OBJSTYLE_NOTDEFAULTICON it is destroyed
 *   with the object.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "wpobject.ih"
#include "wpsint.h"
#include "wpfolder.h"
#include "wpfsys.h"

/* What wpSave* kept: a list per object. */
typedef struct WrpWpSaved {
    struct WrpWpSaved *next;
    char              *cls;
    ULONG              key;
    ULONG              kind;
    ULONG              size;
    unsigned char      data[1];
} WrpWpSaved;

enum { SAVED_STRING = 1, SAVED_LONG, SAVED_DATA };

/* A block of wpAllocMem: its header, then the memory (8-aligned). */
typedef struct WrpWpMem {
    struct WrpWpMem *next;
    ULONG            pad;
} WrpWpMem;

/* The longest value wpSetup reads for one of WPObject's keys. */
#define SETUP_VALUE_MAX 260

/* WPObject's own saved values (wpSaveState): class "WPObject", these keys. */
#define WPOBJ_CLASS        "WPObject"
#define WPOBJ_KEY_TITLE    1
#define WPOBJ_KEY_STYLE    2
#define WPOBJ_KEY_VIEW     3
#define WPOBJ_KEY_OBJECTID 4
#define WPOBJ_KEY_HELPPANEL 5
#define WPOBJ_KEY_HELPLIB   6
#define WPOBJ_KEY_BUTTON    7
#define WPOBJ_KEY_MINWIN    8
#define WPOBJ_KEY_CCVIEW    9
#define WPOBJ_KEY_ICONFILE 10
#define WPOBJ_KEY_ICONRES  11
/* The settings pages' size when the class sets none, in dialog units
 * (Warpine's own). */
#define SETTINGS_PAGE_CX    220
#define SETTINGS_PAGE_CY    150

static void refresh_records( WPObject *somSelf, ULONG what );
static void fill_details( WPObject *obj, PMINIRECORDCORE rec, HWND cnr );

/* A change worth saving: once the object is initialized (not while it is
 * set up or restored). */
#define CHANGED( somSelf ) \
    do { if( WPObjectGetData( somSelf )->initialized ) _wpSaveDeferred( somSelf ); } while( 0 )

static int same_key( const char *a, const char *b, size_t n )
{
    size_t i;
    for( i = 0; i < n; i++ ) {
        char x = a[i], y = b[i];
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 'a' + 'A' );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 'a' + 'A' );
        if( x != y || y == '\0' ) return( 0 );
    }
    return( b[n] == '\0' );
}

/* A setup value equal to word (case-insensitive): the whole value, so
 * "NOPE" or "YESTERDAY" is neither NO nor YES. */
static int same_value( const char *value, const char *word )
{
    size_t n = strlen( word );
    return( same_key( value, word, n ) && value[n] == '\0' );
}

static char *copy_string( const char *s )
{
    size_t n = strlen( s ) + 1;
    char  *p = (char *)SOMMalloc( n );
    if( p ) memcpy( p, s, n );
    return( p );
}

/* ---- WPObject: setup ---- */

/* The key's last occurrence wins: a setup string queued in parts
 * (WinCreateObject, then WinSetObjectData) has the latest value last. */
/* The bytes of the character at p in a setup string (lead:
 * wrp_wps_lead_bytes of the process's codepage): two for a double-byte one,
 * whose second byte may be a '^' that escapes nothing. */
ULONG wrp_wps_setup_char( const char *p, const UCHAR *lead )
{
    UCHAR b = (UCHAR)*p;
    ULONG i;
    for( i = 0; lead[i] || lead[i + 1]; i += 2 ) {
        if( b >= lead[i] && b <= lead[i + 1] ) return( (UCHAR)p[1] >= 0x40 ? 2 : 1 );
    }
    return( 1 );
}

SOM_Scope BOOL SOMLINK wpobj_wpScanSetupString( WPObject *somSelf, PSZ pszSetupString, PSZ pszKey,
                                                PSZ pszValue, PULONG pcbValue )
{
    const char *p = pszSetupString, *from = 0, *to = 0, *v;
    size_t      keylen;
    ULONG       need = 1, i = 0, n;
    UCHAR       lead[WRP_WPS_LEAD_BYTES];
    (void)somSelf;
    if( !p || !pszKey || !pcbValue ) return( FALSE );
    wrp_wps_lead_bytes( 0, lead );
    keylen = strlen( pszKey );
    while( *p ) {
        const char *name = p, *eq = 0;
        /* One "NAME=value" item, up to an unescaped ';'. */
        while( *p && *p != ';' ) {
            if( *p == '^' && p[1] == ';' ) p++;
            else if( *p == '=' && !eq ) eq = p;
            p += wrp_wps_setup_char( p, lead );
        }
        if( eq && (size_t)( eq - name ) == keylen && same_key( name, pszKey, keylen ) ) { from = eq + 1; to = p; }
        if( *p == ';' ) p++;
    }
    if( !from ) return( FALSE );
    for( v = from; v < to; v += n ) { if( *v == '^' && v[1] == ';' ) v++; n = wrp_wps_setup_char( v, lead ); need += n; }
    if( !pszValue ) { *pcbValue = need; return( TRUE ); }
    if( *pcbValue < need ) { *pcbValue = need; return( FALSE ); }
    for( v = from; v < to; ) {
        if( *v == '^' && v[1] == ';' ) v++;
        for( n = wrp_wps_setup_char( v, lead ); n > 0; n-- ) pszValue[i++] = *v++;
    }
    pszValue[i] = '\0';
    *pcbValue = need;
    return( TRUE );
}

/* The value of key in setup, in buf; FALSE when there is none. */
static BOOL setup_value( WPObject *somSelf, PSZ setup, const char *key, char *buf )
{
    ULONG cb = SETUP_VALUE_MAX;
    return( _wpScanSetupString( somSelf, setup, (PSZ)key, buf, &cb ) );
}

static const struct { const char *key; ULONG style; } style_keys[] = {
    { "NOCOPY", OBJSTYLE_NOCOPY },         { "NODELETE", OBJSTYLE_NODELETE },
    { "NODRAG", OBJSTYLE_NODRAG },         { "NODROP", OBJSTYLE_NODROP },
    { "NOLINK", OBJSTYLE_NOLINK },         { "NOSHADOW", OBJSTYLE_NOLINK },
    { "NOMOVE", OBJSTYLE_NOMOVE },         { "NOPRINT", OBJSTYLE_NOPRINT },
    { "NORENAME", OBJSTYLE_NORENAME },     { "NOSETTINGS", OBJSTYLE_NOSETTINGS },
    { "NOTVISIBLE", OBJSTYLE_NOTVISIBLE }, { "TEMPLATE", OBJSTYLE_TEMPLATE },
    { "LOCKEDINPLACE", OBJSTYLE_LOCKEDINPLACE },
};

/* ICONFILE=file: the object's icon from that file (WinLoadFileIcon: an
 * icon file's own icon; one inside a .WAP read through the package,
 * ADR-0170 addendum 2026-12-13), kept with the state. FALSE when the file
 * gives none (the icon stays). */
static BOOL set_icon_file( WPObject *somSelf, const char *file )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    HPOINTER      icon = WinLoadFileIcon( (PCSZ)file, TRUE );
    PSZ           copy;
    if( !icon ) return( FALSE );
    if( !( copy = (PSZ)SOMMalloc( strlen( file ) + 1 ) ) ) { WinFreeFileIcon( icon ); return( FALSE ); }
    strcpy( copy, file );
    /* The icon it had, if its own, goes (wpSetIcon); this one is its own. */
    _wpSetIcon( somSelf, icon );
    _style |= OBJSTYLE_NOTDEFAULTICON;
    if( _iconFile ) SOMFree( _iconFile );
    _iconFile = copy;
    /* The newer setting is the one kept (code review 2026-12-14: a saved
     * ICONRESOURCE came back over it at the next start). */
    if( _iconResource ) { SOMFree( _iconResource ); _iconResource = NULL; }
    return( TRUE );
}

/* The icon file the object's icon came from (ICONFILE=), "" when none:
 * the General page's entry. */
PSZ wrp_wps_icon_file( WPObject *obj )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    return( _iconFile ? _iconFile : (PSZ)"" );
}

/* The General page's icon file: `file`'s icon for the object, kept with
 * its state (FALSE when the file gives none: the icon stays); "" its
 * class's icon again (round eight S4). */
BOOL wrp_wps_set_icon_file( WPObject *obj, const char *file )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    if( file[0] ) {
        if( !set_icon_file( obj, file ) ) return( FALSE );
    } else {
        if( !_iconFile && !( _style & OBJSTYLE_NOTDEFAULTICON ) ) return( TRUE );
        _wpSetIcon( obj, NULLHANDLE );
        _style &= ~OBJSTYLE_NOTDEFAULTICON;
        if( _iconFile ) { SOMFree( _iconFile ); _iconFile = NULL; }
        if( _iconResource ) { SOMFree( _iconResource ); _iconResource = NULL; }
    }
    CHANGED( obj );
    return( TRUE );
}

/* ICONRESOURCE=id,module: the object's icon from icon resource id of
 * module (a module name, or a path: one inside a .WAP too), read from the
 * module's file without loading it (WrpLoadModuleIcon, round six), kept
 * with the state. FALSE when the module gives none (the icon stays). */
static BOOL set_icon_resource( WPObject *somSelf, const char *value )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    const char   *comma = strchr( value, ',' );
    long          id = atol( value );
    HPOINTER      icon;
    PSZ           copy;
    if( !comma || id <= 0 || id > 0xFFFF || !comma[1] ) return( FALSE );
    if( !( icon = WrpLoadModuleIcon( (PCSZ)( comma + 1 ), (ULONG)id ) ) ) return( FALSE );
    if( !( copy = (PSZ)SOMMalloc( strlen( value ) + 1 ) ) ) { WinDestroyPointer( icon ); return( FALSE ); }
    strcpy( copy, value );
    _wpSetIcon( somSelf, icon );
    _style |= OBJSTYLE_NOTDEFAULTICON;
    if( _iconResource ) SOMFree( _iconResource );
    _iconResource = copy;
    if( _iconFile ) { SOMFree( _iconFile ); _iconFile = NULL; }
    return( TRUE );
}

/* WPObject's keys: TITLE, OBJECTID, DEFAULTVIEW, ICONPOS, ICONFILE,
 * ICONRESOURCE, HELPLIBRARY, HELPPANEL, CCVIEW, HIDEBUTTON, MINWIN and the
 * style ones; the others the Reference lists (menus) are accepted and not
 * used yet. */
SOM_Scope BOOL SOMLINK wpobj_wpSetup( WPObject *somSelf, PSZ pszSetupString )
{
    char   value[SETUP_VALUE_MAX];
    size_t i;
    if( !pszSetupString ) return( TRUE );
    if( setup_value( somSelf, pszSetupString, "TITLE", value ) && !_wpSetTitle( somSelf, value ) ) return( FALSE );
    if( setup_value( somSelf, pszSetupString, "OBJECTID", value ) && !_wpSetObjectID( somSelf, value ) ) return( FALSE );
    if( setup_value( somSelf, pszSetupString, "DEFAULTVIEW", value ) ) {
        if( same_value( value, "SETTINGS" ) ) _wpSetDefaultView( somSelf, OPEN_SETTINGS );
        else if( same_value( value, "DEFAULT" ) ) _wpSetDefaultView( somSelf, OPEN_DEFAULT );
        else if( value[0] >= '0' && value[0] <= '9' && value[1] == '\0' )
            _wpSetDefaultView( somSelf, OPEN_USER + (ULONG)( value[0] - '0' ) );
    }
    /* ICONPOS=x,y: the icon's first place in a folder's icon view, in
     * percent of the view (wrp_wps_initial_icon_pos). */
    if( setup_value( somSelf, pszSetupString, "ICONPOS", value ) ) {
        WPObjectData *somThis = WPObjectGetData( somSelf );
        char         *comma = strchr( value, ',' );
        long          x = atol( value ), y = comma ? atol( comma + 1 ) : -1;
        if( comma && x >= 0 && x <= 100 && y >= 0 && y <= 100 ) {
            _iconPosX = x;
            _iconPosY = y;
            _iconPosSet = TRUE;
        }
    }
    if( setup_value( somSelf, pszSetupString, "ICONFILE", value ) ) set_icon_file( somSelf, value );
    if( setup_value( somSelf, pszSetupString, "ICONRESOURCE", value ) ) set_icon_resource( somSelf, value );
    /* HELPLIBRARY=file and HELPPANEL=id: the object's own help
     * (wpSetDefaultHelp). */
    if( setup_value( somSelf, pszSetupString, "HELPLIBRARY", value ) ) {
        WPObjectData *somThis = WPObjectGetData( somSelf );
        _wpSetDefaultHelp( somSelf, _helpPanel, value );
    }
    if( setup_value( somSelf, pszSetupString, "HELPPANEL", value ) ) {
        WPObjectData *somThis = WPObjectGetData( somSelf );
        _wpSetDefaultHelp( somSelf, (ULONG)atol( value ), _helpLibrary );
    }
    /* The Window page's settings (ADR-0144). */
    if( setup_value( somSelf, pszSetupString, "CCVIEW", value ) ) {
        if( same_value( value, "YES" ) ) _wpSetConcurrentView( somSelf, CCVIEW_ON );
        else if( same_value( value, "NO" ) ) _wpSetConcurrentView( somSelf, CCVIEW_OFF );
        else if( same_value( value, "DEFAULT" ) ) _wpSetConcurrentView( somSelf, CCVIEW_DEFAULT );
    }
    if( setup_value( somSelf, pszSetupString, "HIDEBUTTON", value ) ) {
        if( same_value( value, "YES" ) ) _wpSetButtonAppearance( somSelf, HIDEBUTTON );
        else if( same_value( value, "NO" ) ) _wpSetButtonAppearance( somSelf, MINBUTTON );
    }
    if( setup_value( somSelf, pszSetupString, "MINWIN", value ) ) {
        if( same_value( value, "HIDE" ) ) _wpSetMinWindow( somSelf, MINWIN_HIDDEN );
        else if( same_value( value, "VIEWER" ) ) _wpSetMinWindow( somSelf, MINWIN_VIEWER );
        else if( same_value( value, "DESKTOP" ) ) _wpSetMinWindow( somSelf, MINWIN_DESKTOP );
    }
    for( i = 0; i < sizeof( style_keys ) / sizeof( style_keys[0] ); i++ ) {
        ULONG style;
        if( !setup_value( somSelf, pszSetupString, style_keys[i].key, value ) ) continue;
        style = _wpQueryStyle( somSelf );
        if( same_value( value, "YES" ) ) _wpSetStyle( somSelf, style | style_keys[i].style );
        else if( same_value( value, "NO" ) ) _wpSetStyle( somSelf, style & ~style_keys[i].style );
    }
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetupOnce( WPObject *somSelf, PSZ pszSetupString )
{
    return( _wpSetup( somSelf, pszSetupString ) );
}

/* ---- WPObject: data ---- */

static void live_add( WPObject *obj );
static void live_remove( WPObject *obj );

SOM_Scope void SOMLINK wpobj_wpInitData( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    _style = _wpclsQueryStyle( (M_WPObject *)_somGetClass( somSelf ) );
    _defaultView = OPEN_DEFAULT;
    live_add( somSelf );
}

static void close_views( WPObject *somSelf, BOOL keep_running );
static void destroy_views( WPObject *somSelf );

SOM_Scope void SOMLINK wpobj_wpUnInitData( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    PUSEITEM      u;
    /* Its views and folder pickers close as wpFree closes them; made
     * dormant (somFree without wpFree) they kept it in their window words
     * after it was freed. One that will not close is destroyed (ADR-0191
     * rule 8). A freed object's are closed already: nothing is left. */
    close_views( somSelf, TRUE );
    destroy_views( somSelf );
    wrp_wps_forget_view_object( somSelf );
    wrp_wps_close_pickers( somSelf );
    /* Out of every container first (its use items are wpAllocMem's). */
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, NULL ) ) != NULL ) {
        if( !_wpCnrRemoveObject( somSelf, ( (PRECORDITEM)( u + 1 ) )->hwndCnr ) ) _wpDeleteFromObjUseList( somSelf, u );
    }
    /* Out of its folder's content: the folder would keep (and later
     * unlock) a freed object (ADR-0191 rule 8). WPFileSystem's own
     * uninit has done it for a file already; a second is no change. */
    if( _folder ) {
        /* Without a call on the folder, which may be gone (round three's
         * review). */
        wrp_wps_unlist_everywhere( somSelf );
        _folder = 0;
    }
    WrpWpSaved   *s = (WrpWpSaved *)_saved;
    WrpWpMem     *m = (WrpWpMem *)_memory;
    while( s ) { WrpWpSaved *next = s->next; SOMFree( s->cls ); SOMFree( s ); s = next; }
    while( m ) { WrpWpMem *next = m->next; SOMFree( m ); m = next; }
    _saved = _memory = 0;
    _useList = 0;
    if( _icon && ( _style & OBJSTYLE_NOTDEFAULTICON ) ) WinDestroyPointer( _icon );
    _icon = 0;
    wrp_wps_unregister( somSelf );
    if( _title ) SOMFree( _title );
    if( _objectID ) SOMFree( _objectID );
    if( _helpLibrary ) SOMFree( _helpLibrary );
    if( _iconFile ) SOMFree( _iconFile );
    if( _iconResource ) SOMFree( _iconResource );
    _title = _objectID = _helpLibrary = _iconFile = _iconResource = 0;
    _helpPanel = 0;
}

/* The open views' frame titles, "<title> - <view>" as wpRegisterView
 * made them, follow a new title: the old title at their start becomes the
 * new one, the view's name after it kept. Both as the user sees them
 * (wrp_wps_shown_title). */
void wrp_wps_retitle_views( WPObject *somSelf, const char *old, const char *now )
{
    PUSEITEM u = NULL;
    size_t   n_old = strlen( old ), n_now = strlen( now );
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        HWND  frame = (HWND)( (PVIEWITEM)( u + 1 ) )->handle;
        char  text[WP_MAX_TITLE * 2 + 4], out[WP_MAX_TITLE * 2 + 4];
        LONG  len;
        if( !frame ) continue;
        len = WinQueryWindowText( frame, sizeof( text ), text );
        if( len < 0 || (size_t)len < n_old || strncmp( text, old, n_old ) != 0 ) continue;
        if( n_now + ( (size_t)len - n_old ) >= sizeof( out ) ) continue;
        memcpy( out, now, n_now );
        memcpy( out + n_now, text + n_old, (size_t)len - n_old + 1 );
        WinSetWindowText( frame, out );
    }
}

SOM_Scope BOOL SOMLINK wpobj_wpSetTitle( WPObject *somSelf, PSZ pszNewTitle )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    char         *copy;
    char          shown[WP_MAX_TITLE];
    BOOL          open = _wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL ) != NULL;
    if( !pszNewTitle || strlen( pszNewTitle ) >= WP_MAX_TITLE ) return( FALSE );
    if( !( copy = copy_string( pszNewTitle ) ) ) return( FALSE );
    if( open ) snprintf( shown, sizeof( shown ), "%s", _title ? wrp_wps_shown_title( somSelf ) : (PSZ)"" );
    if( _title ) SOMFree( _title );
    _title = copy;
    if( open ) wrp_wps_retitle_views( somSelf, shown, wrp_wps_shown_title( somSelf ) );
    refresh_records( somSelf, CMA_TEXTCHANGED );
    if( _initialized ) wrp_wps_refilter( somSelf );
    CHANGED( somSelf );
    return( TRUE );
}

SOM_Scope PSZ SOMLINK wpobj_wpQueryTitle( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    return( _title ? _title : (PSZ)"" );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetStyle( WPObject *somSelf, ULONG ulNewStyle )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    _style = ulNewStyle;
    CHANGED( somSelf );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpobj_wpQueryStyle( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->style );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetDefaultView( WPObject *somSelf, ULONG ulView )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    _defaultView = ulView;
    CHANGED( somSelf );
    return( TRUE );
}

/* The object's own view, else (OPEN_DEFAULT) its class's. */
SOM_Scope ULONG SOMLINK wpobj_wpQueryDefaultView( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    if( _defaultView != OPEN_DEFAULT ) return( _defaultView );
    return( _wpclsQueryDefaultView( (M_WPObject *)_somGetClass( somSelf ) ) );
}

/* An object ID is "<NAME>". */
SOM_Scope BOOL SOMLINK wpobj_wpSetObjectID( WPObject *somSelf, PSZ pszObjectID )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    size_t        n = pszObjectID ? strlen( pszObjectID ) : 0;
    char         *copy;
    if( n < 3 || n >= WP_MAX_TITLE || pszObjectID[0] != '<' || pszObjectID[n - 1] != '>' ) return( FALSE );
    if( !( copy = copy_string( pszObjectID ) ) ) return( FALSE );
    if( _objectID ) SOMFree( _objectID );
    _objectID = copy;
    CHANGED( somSelf );
    return( TRUE );
}

SOM_Scope PSZ SOMLINK wpobj_wpQueryObjectID( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->objectID );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetError( WPObject *somSelf, ULONG ulErrorId )
{
    WPObjectGetData( somSelf )->error = ulErrorId;
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpobj_wpQueryError( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->error );
}

/* ---- WPObject: memory ---- */

SOM_Scope PBYTE SOMLINK wpobj_wpAllocMem( WPObject *somSelf, ULONG cbBytes, PULONG prc )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    WrpWpMem     *m = 0;
    if( cbBytes <= 0x7FFFFFFFUL - sizeof( WrpWpMem ) ) m = (WrpWpMem *)SOMMalloc( sizeof( WrpWpMem ) + cbBytes );
    if( !m ) {
        if( prc ) *prc = ERROR_NOT_ENOUGH_MEMORY;
        return( 0 );
    }
    m->next = (WrpWpMem *)_memory;
    _memory = m;
    if( prc ) *prc = NO_ERROR;
    return( (PBYTE)( m + 1 ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpFreeMem( WPObject *somSelf, PBYTE pByte )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    WrpWpMem    **link = (WrpWpMem **)&_memory;
    for( ; *link; link = &( *link )->next ) {
        if( (PBYTE)( *link + 1 ) == pByte ) {
            WrpWpMem *m = *link;
            *link = m->next;
            SOMFree( m );
            return( TRUE );
        }
    }
    return( FALSE );
}

/* ---- WPObject: save and restore ---- */

static WrpWpSaved **find_saved( WPObjectData *somThis, const char *cls, ULONG key )
{
    WrpWpSaved **link = (WrpWpSaved **)&_saved;
    for( ; *link; link = &( *link )->next )
        if( ( *link )->key == key && strcmp( ( *link )->cls, cls ) == 0 ) return( link );
    return( link );
}

static BOOL save( WPObject *somSelf, PSZ cls, ULONG key, ULONG kind, const void *data, ULONG size )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    WrpWpSaved  **link, *s;
    if( !cls || ( size && !data ) || size > 0x7FFFFFFFUL - sizeof( WrpWpSaved ) ) return( FALSE );
    if( !( s = (WrpWpSaved *)SOMMalloc( sizeof( WrpWpSaved ) + size ) ) ) return( FALSE );
    if( !( s->cls = copy_string( cls ) ) ) { SOMFree( s ); return( FALSE ); }
    s->key = key;
    s->kind = kind;
    s->size = size;
    if( size ) memcpy( s->data, data, size );
    link = find_saved( somThis, cls, key );
    if( *link ) {
        s->next = ( *link )->next;
        SOMFree( ( *link )->cls );
        SOMFree( *link );
    } else {
        s->next = 0;
    }
    *link = s;
    return( TRUE );
}

/* What was saved under (cls, key) as kind; NULL when nothing was. */
static WrpWpSaved *saved( WPObject *somSelf, PSZ cls, ULONG key, ULONG kind )
{
    WrpWpSaved *s;
    if( !cls ) return( 0 );
    s = *find_saved( WPObjectGetData( somSelf ), cls, key );
    return( s && s->kind == kind ? s : 0 );
}

/* Copy a saved block to (value, *pcb): its size alone when value is NULL;
 * FALSE (and the size needed) when the buffer is too small. */
static BOOL restore( WrpWpSaved *s, void *value, PULONG pcb )
{
    if( !s || !pcb ) return( FALSE );
    if( value && *pcb < s->size ) { *pcb = s->size; return( FALSE ); }
    if( value ) memcpy( value, s->data, s->size );
    *pcb = s->size;
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpobj_wpSaveString( WPObject *somSelf, PSZ pszClass, ULONG ulKey, PSZ pszValue )
{
    return( pszValue && save( somSelf, pszClass, ulKey, SAVED_STRING, pszValue, strlen( pszValue ) + 1 ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpRestoreString( WPObject *somSelf, PSZ pszClass, ULONG ulKey, PSZ pszValue, PULONG pcbValue )
{
    return( restore( saved( somSelf, pszClass, ulKey, SAVED_STRING ), pszValue, pcbValue ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpSaveLong( WPObject *somSelf, PSZ pszClass, ULONG ulKey, ULONG ulValue )
{
    return( save( somSelf, pszClass, ulKey, SAVED_LONG, &ulValue, sizeof( ulValue ) ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpRestoreLong( WPObject *somSelf, PSZ pszClass, ULONG ulKey, PULONG pulValue )
{
    ULONG cb = sizeof( ULONG );
    return( pulValue && restore( saved( somSelf, pszClass, ulKey, SAVED_LONG ), pulValue, &cb ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpSaveData( WPObject *somSelf, PSZ pszClass, ULONG ulKey, PBYTE pValue, ULONG cbValue )
{
    return( save( somSelf, pszClass, ulKey, SAVED_DATA, pValue, cbValue ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpRestoreData( WPObject *somSelf, PSZ pszClass, ULONG ulKey, PBYTE pValue, PULONG pcbValue )
{
    return( restore( saved( somSelf, pszClass, ulKey, SAVED_DATA ), pValue, pcbValue ) );
}

/* WPObject's own state: title, style, default view, object ID and its own
 * help panel and library. */
SOM_Scope BOOL SOMLINK wpobj_wpSaveState( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    BOOL          ok = _wpSaveString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_TITLE, _title ? _title : (PSZ)"" )
                       && _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_STYLE, _style )
                       && _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_VIEW, _defaultView );
    if( ok && _objectID ) ok = _wpSaveString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_OBJECTID, _objectID );
    /* Both always, so a value cleared since is not restored ("": the
     * class's library). */
    if( ok ) ok = _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_HELPPANEL, _helpPanel );
    if( ok ) ok = _wpSaveString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_HELPLIB, _helpLibrary ? _helpLibrary : (PSZ)"" );
    if( ok ) ok = _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_BUTTON, _buttonAppearance );
    if( ok ) ok = _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_MINWIN, _minWindow );
    if( ok ) ok = _wpSaveLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_CCVIEW, _concurrentView );
    /* Both always too: one replaced by the other is not restored. */
    if( ok ) ok = _wpSaveString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_ICONFILE, _iconFile ? _iconFile : (PSZ)"" );
    if( ok ) ok = _wpSaveString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_ICONRES, _iconResource ? _iconResource : (PSZ)"" );
    return( ok );
}

/* What wpSaveState kept, back through the setters (which save nothing
 * meanwhile: the values are the saved ones); a value not there is left as
 * it is. */
SOM_Scope BOOL SOMLINK wpobj_wpRestoreState( WPObject *somSelf, ULONG ulReserved )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    BOOL          was = _initialized;
    char          text[WP_MAX_TITLE];
    ULONG         cb, value;
    (void)ulReserved;
    _initialized = FALSE;
    cb = sizeof( text );
    if( _wpRestoreString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_TITLE, text, &cb ) ) _wpSetTitle( somSelf, text );
    if( _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_STYLE, &value ) ) _wpSetStyle( somSelf, value );
    if( _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_VIEW, &value ) ) _wpSetDefaultView( somSelf, value );
    cb = sizeof( text );
    if( _wpRestoreString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_OBJECTID, text, &cb ) ) _wpSetObjectID( somSelf, text );
    {
        char  lib[CCHMAXPATH];
        ULONG panel = 0;
        BOOL  has_panel = _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_HELPPANEL, &panel );
        cb = sizeof( lib );
        if( !_wpRestoreString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_HELPLIB, lib, &cb ) ) lib[0] = '\0';
        if( has_panel || lib[0] ) _wpSetDefaultHelp( somSelf, panel, lib );
    }
    if( _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_BUTTON, &value ) ) _wpSetButtonAppearance( somSelf, value );
    if( _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_MINWIN, &value ) ) _wpSetMinWindow( somSelf, value );
    if( _wpRestoreLong( somSelf, WPOBJ_CLASS, WPOBJ_KEY_CCVIEW, &value ) ) _wpSetConcurrentView( somSelf, value );
    {
        char file[CCHMAXPATH];
        cb = sizeof( file );
        if( _wpRestoreString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_ICONFILE, file, &cb ) && file[0] ) set_icon_file( somSelf, file );
        cb = sizeof( file );
        if( _wpRestoreString( somSelf, WPOBJ_CLASS, WPOBJ_KEY_ICONRES, file, &cb ) && file[0] ) set_icon_resource( somSelf, file );
    }
    _initialized = was;
    return( TRUE );
}

/* ---- The saved values as a record's part ----
 * count, then for each: class name length, the name, key, kind, size,
 * the data (every number four bytes, little-endian as the machine). */

static unsigned char *put_word( unsigned char *p, ULONG v ) { memcpy( p, &v, 4 ); return( p + 4 ); }

ULONG wrp_wps_store_write( WPObject *obj, unsigned char *buf, ULONG cap )
{
    WrpWpSaved *s;
    ULONG       need = 4, count = 0;
    for( s = (WrpWpSaved *)WPObjectGetData( obj )->saved; s; s = s->next ) {
        need += 4 + (ULONG)strlen( s->cls ) + 12 + s->size;
        count++;
    }
    if( buf && cap >= need ) {
        unsigned char *p = put_word( buf, count );
        for( s = (WrpWpSaved *)WPObjectGetData( obj )->saved; s; s = s->next ) {
            ULONG n = (ULONG)strlen( s->cls );
            p = put_word( p, n );
            memcpy( p, s->cls, n );
            p = put_word( put_word( put_word( p + n, s->key ), s->kind ), s->size );
            memcpy( p, s->data, s->size );
            p += s->size;
        }
    }
    return( need );
}

unsigned char *wrp_wps_record_make( WPObject *obj, ULONG *size )
{
    const char    *cls = _somGetClassName( obj );
    ULONG          name = (ULONG)strlen( cls ), part = wrp_wps_store_write( obj, 0, 0 ), head[3];
    unsigned char *rec;
    *size = 12 + name + part;
    if( *size > WRP_WPS_MAX_RECORD || !( rec = (unsigned char *)SOMMalloc( *size ) ) ) return( 0 );
    head[0] = WRP_WPS_RECORD_MAGIC;
    head[1] = WRP_WPS_RECORD_VERSION;
    head[2] = name;
    memcpy( rec, head, sizeof( head ) );
    memcpy( rec + 12, cls, name );
    wrp_wps_store_write( obj, rec + 12 + name, part );
    return( rec );
}

BOOL wrp_wps_record_is_newer( const unsigned char *rec, ULONG size )
{
    ULONG head[2];
    if( !rec || size < sizeof( head ) ) return( FALSE );
    memcpy( head, rec, sizeof( head ) );
    return( head[0] == WRP_WPS_RECORD_MAGIC && head[1] > WRP_WPS_RECORD_VERSION );
}

BOOL wrp_wps_record_parse( const unsigned char *rec, ULONG size, char *name,
                           const unsigned char **part, ULONG *part_len )
{
    ULONG head[3];
    if( !rec || size < 12 ) return( FALSE );
    memcpy( head, rec, sizeof( head ) );
    if( head[0] != WRP_WPS_RECORD_MAGIC || head[1] != WRP_WPS_RECORD_VERSION || head[2] >= WP_MAX_TITLE || head[2] > size - 12 )
        return( FALSE );
    memcpy( name, rec + 12, head[2] );
    name[head[2]] = '\0';
    *part = rec + 12 + head[2];
    *part_len = size - 12 - head[2];
    return( TRUE );
}

static BOOL get_word( const unsigned char **p, const unsigned char *end, ULONG *v )
{
    if( end - *p < 4 ) return( FALSE );
    memcpy( v, *p, 4 );
    *p += 4;
    return( TRUE );
}

BOOL wrp_wps_store_read( WPObject *obj, const unsigned char *buf, ULONG len )
{
    const unsigned char *p = buf, *end = buf + len;
    ULONG                count, i;
    char                 cls[WP_MAX_TITLE];
    if( !get_word( &p, end, &count ) ) return( FALSE );
    for( i = 0; i < count; i++ ) {
        ULONG n, key, kind, size;
        if( !get_word( &p, end, &n ) || n >= sizeof( cls ) || (ULONG)( end - p ) < n ) return( FALSE );
        memcpy( cls, p, n );
        cls[n] = '\0';
        p += n;
        if( !get_word( &p, end, &key ) || !get_word( &p, end, &kind ) || !get_word( &p, end, &size ) ) return( FALSE );
        if( (ULONG)( end - p ) < size || kind < SAVED_STRING || kind > SAVED_DATA ) return( FALSE );
        if( kind == SAVED_STRING && ( size == 0 || p[size - 1] != '\0' ) ) return( FALSE );
        if( !save( obj, cls, key, kind, p, size ) ) return( FALSE );
        p += size;
    }
    return( p == end );
}

SOM_Scope BOOL SOMLINK wpobj_wpSaveImmediate( WPObject *somSelf )
{
    return( _wpSaveState( somSelf ) );
}

/* Saved at once: there is no deferred-save thread yet. */
SOM_Scope BOOL SOMLINK wpobj_wpSaveDeferred( WPObject *somSelf )
{
    return( _wpSaveImmediate( somSelf ) );
}

/* ---- WPObject: lifetime ---- */

static void close_views( WPObject *somSelf, BOOL keep_running );

/* Its views and folder pickers closed first: each keeps the object in its
 * window words, which would then point at freed memory. A running program
 * (WPProgram's OPEN_RUNNING item) is not a window: deleting its program
 * object does not end it. */
SOM_Scope BOOL SOMLINK wpobj_wpFree( WPObject *somSelf )
{
    if( !wrp_wps_free_begin( somSelf ) ) return( FALSE );
    close_views( somSelf, TRUE );
    wrp_wps_close_pickers( somSelf );
    _somFree( somSelf );
    WRP_WPS_CHECK( "wpFree" );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpobj_wpConfirmDelete( WPObject *somSelf, ULONG fConfirmations )
{
    (void)fConfirmations;
    return( ( _wpQueryStyle( somSelf ) & OBJSTYLE_NODELETE ) ? NO_DELETE : OK_DELETE );
}

SOM_Scope ULONG SOMLINK wpobj_wpDelete( WPObject *somSelf, ULONG fConfirmations )
{
    ULONG rc = _wpConfirmDelete( somSelf, fConfirmations );
    if( rc == OK_DELETE && !_wpFree( somSelf ) ) return( NO_DELETE );
    return( rc );
}

SOM_Scope BOOL SOMLINK wpobj_wpIsObjectInitialized( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->initialized );
}

/* ---- Lock holders (ADR-0191 addendum 2026-12-13) ----
 * A lock keeps an object from going dormant; wpFree also waits for the
 * locks other threads hold, so none of them uses it after it is freed.
 * Each lock is counted for the thread that took it (four by id, the rest
 * together), or for the folder listing it was handed to. All in the
 * critical section. */

#define LOCK_SLOTS ( sizeof( ( (WPObjectData *)0 )->lockTids ) / sizeof( ULONG ) )

/* No lock but the listings': no thread holds any (counts a lock given
 * back by another thread than took it left behind are dropped). */
static void settle_holders_locked( WPObjectData *somThis )
{
    ULONG k;
    if( _locks != _lockListed ) return;
    for( k = 0; k < LOCK_SLOTS; k++ ) _lockCounts[k] = 0;
    _lockOthers = 0;
}

/* One lock more, the calling thread's. */
static void hold_locked( WPObject *obj )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    ULONG         me = (ULONG)wrp_wps_this_thread(), k, free_slot = LOCK_SLOTS;
    _locks++;
    for( k = 0; k < LOCK_SLOTS; k++ ) {
        if( _lockCounts[k] && _lockTids[k] == me ) { _lockCounts[k]++; return; }
        if( !_lockCounts[k] && free_slot == LOCK_SLOTS ) free_slot = k;
    }
    if( free_slot < LOCK_SLOTS ) {
        _lockTids[free_slot] = me;
        _lockCounts[free_slot] = 1;
    } else {
        _lockOthers++;
    }
}

/* One lock fewer: the calling thread's, else one of the threads past the
 * slots. A lock given back by a thread that holds none (another thread
 * took it) comes off no thread's count: which one's it was is not known,
 * so the holders stay counted until the object holds no lock at all
 * (code review, round five: taking it off an arbitrary holder let that
 * holder's object be freed under it). FALSE when it holds none but
 * listings'. */
static BOOL release_locked( WPObject *obj )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    ULONG         me = (ULONG)wrp_wps_this_thread(), k;
    BOOL          done = FALSE;
    if( _locks <= _lockListed ) return( FALSE );
    _locks--;
    for( k = 0; k < LOCK_SLOTS && !done; k++ ) {
        if( _lockCounts[k] && _lockTids[k] == me ) { _lockCounts[k]--; done = TRUE; }
    }
    if( !done && _lockOthers ) _lockOthers--;
    settle_holders_locked( somThis );
    return( TRUE );
}

/* The locks threads other than the calling one may hold: those counted
 * for them, but never more than the locks held but the caller's own and
 * the listings' (stale counts, kept as above, then refuse a free, never
 * allow one). */
static ULONG others_locked( WPObject *obj )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    ULONG         me = (ULONG)wrp_wps_this_thread(), mine = 0, others = _lockOthers, k, held;
    for( k = 0; k < LOCK_SLOTS; k++ ) {
        if( !_lockCounts[k] ) continue;
        if( _lockTids[k] == me ) mine = _lockCounts[k];
        else others += _lockCounts[k];
    }
    held = _locks - _lockListed;
    if( others > held ) others = held;
    /* The caller's own count holds: what is left past it is others'. */
    if( held > mine && others < held - mine ) others = held - mine;
    return( others );
}

void wrp_wps_lock_to_listing_locked( WPObject *obj )
{
    if( release_locked( obj ) ) {
        WPObjectGetData( obj )->locks++;
        WPObjectGetData( obj )->lockListed++;
    }
}

void wrp_wps_unlock_listed_locked( WPObject *obj )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    if( _lockListed ) { _lockListed--; _locks--; }
    settle_holders_locked( somThis );
}

ULONG wrp_wps_listed_locks( WPObject *obj )
{
    return( WPObjectGetData( obj )->lockListed );
}

BOOL wrp_wps_dying_locked( WPObject *obj )
{
    return( WPObjectGetData( obj )->dying );
}

/* A wpFree refused after wrp_wps_free_begin (the file could not be
 * deleted, a folder's contents refused): the object stays, and look-ups
 * hand it out again (code review, round five: it stayed dying, never to
 * be found). */
void wrp_wps_free_abort( WPObject *obj )
{
    DosEnterCritSec();
    WPObjectGetData( obj )->dying = FALSE;
    DosExitCritSec();
}

/* How long wpFree waits for other threads' locks, in steps of
 * FREE_WAIT_STEP_MS (Warpine's choice, unverified): 2 s. */
#define FREE_WAIT_STEPS   2000
#define FREE_WAIT_STEP_MS 1

/* wpFree's first step, in every class's override: once no other thread
 * holds a lock on `obj`, it is marked dying, so no look-up hands it out
 * again. FALSE when other threads still hold it after the wait: the free
 * is refused (ADR-0191 addendum 2026-12-13). A second call (a parent
 * class's wpFree) finds it dying already. */
BOOL wrp_wps_free_begin( WPObject *obj )
{
    ULONG step;
    for( step = 0; step < FREE_WAIT_STEPS; step++ ) {
        BOOL ok;
        DosEnterCritSec();
        ok = WPObjectGetData( obj )->dying || others_locked( obj ) == 0;
        if( ok ) WPObjectGetData( obj )->dying = TRUE;
        DosExitCritSec();
        if( ok ) return( TRUE );
        DosSleep( FREE_WAIT_STEP_MS );
    }
    return( FALSE );
}

/* Lock counts change in the critical section: several threads lock and
 * unlock one object (ADR-0191 rule 8). */
SOM_Scope void SOMLINK wpobj_wpLockObject( WPObject *somSelf )
{
    DosEnterCritSec();
    hold_locked( somSelf );
    DosExitCritSec();
}

SOM_Scope BOOL SOMLINK wpobj_wpUnlockObject( WPObject *somSelf )
{
    BOOL ok;
    DosEnterCritSec();
    ok = release_locked( somSelf );
    DosExitCritSec();
    return( ok );
}

SOM_Scope BOOL SOMLINK wpobj_wpIsLocked( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->locks != 0 );
}

SOM_Scope WPFolder *SOMLINK wpobj_wpQueryFolder( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->folder );
}

void wrp_wps_unset_folder_locked( WPObject *obj, WPFolder *folder )
{
    if( WPObjectGetData( obj )->folder == folder ) WPObjectGetData( obj )->folder = 0;
}

WPFolder *wrp_wps_folder_of_locked( WPObject *obj )
{
    return( WPObjectGetData( obj )->folder );
}

BOOL wrp_wps_lock_live_locked( WPObject *obj )
{
    /* One another thread is freeing is not handed out (code review,
     * round five: its free does not wait for a lock taken after it
     * began). */
    if( WPObjectGetData( obj )->dying ) return( FALSE );
    hold_locked( obj );
    return( TRUE );
}

void wrp_wps_unlock_live_locked( WPObject *obj )
{
    release_locked( obj );
}

void wrp_wps_set_folder_locked( WPObject *obj, WPFolder *folder )
{
    WPObjectGetData( obj )->folder = folder;
}

void wrp_wps_set_initialized( WPObject *obj )
{
    WPObjectGetData( obj )->initialized = TRUE;
}

/* No storage, no handle. */
SOM_Scope HOBJECT SOMLINK wpobj_wpQueryHandle( WPObject *somSelf )
{
    (void)somSelf;
    return( NULLHANDLE );
}

/* ---- Every live object of the process ----
 * Each object from its wpInitData to the start of its somDestruct, in a
 * critical section: a pointer, a serial or a drag item's record kept across
 * a call is checked against it (wrp_wps_lock_if_awake). The awake
 * lists hold only objects with a handle or a file, so a transient object,
 * or an abstract one not saved yet, was refused (code review 2026-12-12). */

/* The record a dragged object's DRAGITEM names as its ulItemID: laid out
 * as a container's (OBJECT_FROM_PREC: the object right behind, unaligned
 * in a WE program), one an object, never freed. */
#pragma pack( push, 1 )
typedef struct WrpDragRecord {
    MINIRECORDCORE        rec;
    WPObject             *obj;   /* NULL once the object went */
    struct WrpDragRecord *next;  /* among the retired */
} WrpDragRecord;
#pragma pack( pop )
_Static_assert( offsetof( WrpDragRecord, obj ) == sizeof( MINIRECORDCORE ), "OBJECT_FROM_PREC finds the object" );

typedef struct WrpWpLive {
    struct WrpWpLive *next;
    WPObject         *obj;
    /* Never given twice in the process (until it wraps, at 2^32 objects):
     * an object made later at a freed one's address has another, so a
     * serial kept across a call cannot name the new object (code review
     * 2026-12-12). */
    ULONG             serial;
    /* What its drag items name (made at the first), or NULL. */
    WrpDragRecord    *drag;
} WrpWpLive;

static WrpWpLive *live;
static ULONG      next_serial;

/* The drag records of objects that went, the oldest first: used again
 * only when more than DRAG_RECORDS_KEPT wait, so that an item still in a
 * drag does not name an object made since (Warpine's own bound). */
#define DRAG_RECORDS_KEPT 1024
static WrpDragRecord *retired, *last_retired;
static ULONG          retired_count;

/* Whether `obj` is live; the caller is in the critical section. */
static BOOL live_locked( WPObject *obj );
BOOL wrp_wps_live_locked( WPObject *obj )
{
    return( live_locked( obj ) );
}

static BOOL live_locked( WPObject *obj )
{
    WrpWpLive *l;
    for( l = live; l; l = l->next ) if( l->obj == obj ) return( TRUE );
    return( FALSE );
}

static void live_add( WPObject *obj )
{
    WrpWpLive *l = (WrpWpLive *)SOMMalloc( sizeof( *l ) );
    if( !l ) return;
    l->obj = obj;
    l->drag = NULL;
    DosEnterCritSec();
    if( live_locked( obj ) ) {
        DosExitCritSec();
        SOMFree( l );
        return;
    }
    if( !++next_serial ) ++next_serial;
    l->serial = next_serial;
    l->next = live;
    live = l;
    DosExitCritSec();
}

static void live_remove( WPObject *obj )
{
    WrpWpLive **link, *gone = 0;
    DosEnterCritSec();
    for( link = &live; *link; link = &( *link )->next ) {
        if( ( *link )->obj == obj ) {
            gone = *link;
            *link = gone->next;
            if( gone->drag ) {
                gone->drag->obj = NULL;
                gone->drag->next = NULL;
                if( retired ) last_retired->next = gone->drag;
                else retired = gone->drag;
                last_retired = gone->drag;
                retired_count++;
            }
            break;
        }
    }
    DosExitCritSec();
    if( gone ) SOMFree( gone );
}

/* Live object `obj`'s drag record as an item's ulItemID; 0 for an object
 * not live, or without memory. */
static ULONG drag_record_of( WPObject *obj )
{
    WrpWpLive     *l;
    WrpDragRecord *made = NULL, *r = NULL;
    BOOL           found;
    for( ;; ) {
        DosEnterCritSec();
        for( l = live; l && l->obj != obj; ) l = l->next;
        found = l != NULL;
        if( found && !l->drag ) {
            if( !made && retired_count > DRAG_RECORDS_KEPT ) {
                made = retired;
                retired = made->next;
                retired_count--;
            }
            if( made ) {
                memset( made, 0, sizeof( *made ) );
                made->rec.cb = sizeof( made->rec );
                made->obj = obj;
                l->drag = made;
                made = NULL;
            }
        }
        r = found ? l->drag : NULL;
        DosExitCritSec();
        if( r || !found || !( made = (WrpDragRecord *)SOMMalloc( sizeof( *made ) ) ) ) break;
    }
    /* Another thread made it meanwhile, or the object went. */
    if( made ) SOMFree( made );
    return( (ULONG)(ULONG_PTR)r );
}

/* The awake object whose drag record is `id`, locked, or NULL; `id` is
 * compared, never followed. */
static WPObject *lock_drag_record( ULONG id )
{
    WrpWpLive *l;
    WPObject  *obj = NULL;
    if( !id ) return( NULL );
    DosEnterCritSec();
    for( l = live; l && (ULONG)(ULONG_PTR)l->drag != id; ) l = l->next;
    if( l && !WPObjectGetData( l->obj )->dying ) {
        obj = l->obj;
        hold_locked( obj );
    }
    DosExitCritSec();
    return( obj );
}

ULONG wrp_wps_serial( WPObject *obj )
{
    WrpWpLive *l;
    ULONG      s = 0;
    DosEnterCritSec();
    for( l = live; l && !s; l = l->next ) if( l->obj == obj ) s = l->serial;
    DosExitCritSec();
    return( s );
}

/* The live object of serial `s`, in the critical section, or NULL. */
static WPObject *of_serial_locked( ULONG s )
{
    WrpWpLive *l;
    if( !s ) return( NULL );
    for( l = live; l; l = l->next ) if( l->serial == s ) return( l->obj );
    return( NULL );
}

WPObject *wrp_wps_lock_serial( ULONG s )
{
    WPObject *obj;
    DosEnterCritSec();
    if( ( obj = of_serial_locked( s ) ) != NULL ) {
        if( WPObjectGetData( obj )->dying ) obj = NULL;
        else hold_locked( obj );
    }
    DosExitCritSec();
    return( obj );
}

BOOL wrp_wps_unlock_serial( ULONG s )
{
    WPObject *obj;
    DosEnterCritSec();
    if( ( obj = of_serial_locked( s ) ) != NULL ) release_locked( obj );
    DosExitCritSec();
    return( obj != NULL );
}

BOOL wrp_wps_each_live_locked( BOOL ( *f )( WPObject *, void * ), void *arg )
{
    WrpWpLive *l;
    for( l = live; l; l = l->next ) if( !f( l->obj, arg ) ) return( FALSE );
    return( TRUE );
}

/* ---- The awake objects with a handle ----
 * A list per process, changed and read in a critical section so the
 * classes can be used from several threads at once. */

typedef struct WrpWpAwake {
    struct WrpWpAwake *next;
    HOBJECT            handle;
    WPObject          *obj;
    /* Its state whole: until then another thread asking for the handle
     * waits rather than using it half made (round four, ADR-0191 rule 8). */
    BOOL               ready;
    /* The thread making it, which may use it before it is ready (its own
     * restore asking for its handle). */
    TID                maker;
} WrpWpAwake;

/* How long a thread waits for another's object of a handle to be ready, in
 * steps of WAIT_STEP_MS (Warpine's choice, unverified). */
#define WAIT_STEPS   2000
#define WAIT_STEP_MS 1

static WrpWpAwake *awake;

/* The awake object of handle `h`; the caller is in the critical section. */
static WPObject *lookup_locked( HOBJECT h )
{
    WrpWpAwake *a;
    for( a = awake; a; a = a->next ) if( a->handle == h ) return( a->obj );
    return( 0 );
}

BOOL wrp_wps_lock_if_awake( WPObject *obj )
{
    BOOL found = FALSE;
    if( !obj ) return( FALSE );
    DosEnterCritSec();
    found = live_locked( obj ) && !WPObjectGetData( obj )->dying;
    if( found ) hold_locked( obj );
    DosExitCritSec();
    return( found );
}

BOOL wrp_wps_unlock_if_awake( WPObject *obj )
{
    BOOL found = FALSE;
    if( !obj ) return( FALSE );
    DosEnterCritSec();
    found = live_locked( obj );
    if( found ) release_locked( obj );
    DosExitCritSec();
    return( found );
}

BOOL wrp_wps_register( HOBJECT h, WPObject *obj, BOOL ready )
{
    WrpWpAwake *a;
    BOOL        ok = FALSE;
    if( !h ) return( FALSE );
    if( !( a = (WrpWpAwake *)SOMMalloc( sizeof( *a ) ) ) ) return( FALSE );
    a->handle = h;
    a->obj = obj;
    a->ready = ready;
    a->maker = wrp_wps_this_thread();
    DosEnterCritSec();
    if( !lookup_locked( h ) ) {
        a->next = awake;
        awake = a;
        ok = TRUE;
    }
    DosExitCritSec();
    if( !ok ) SOMFree( a );
    return( ok );
}

void wrp_wps_unregister( WPObject *obj )
{
    WrpWpAwake **link, *gone = 0;
    DosEnterCritSec();
    link = &awake;
    while( *link ) {
        if( ( *link )->obj == obj ) {
            WrpWpAwake *a = *link;
            *link = a->next;
            a->next = gone;
            gone = a;
        } else {
            link = &( *link )->next;
        }
    }
    DosExitCritSec();
    while( gone ) {
        WrpWpAwake *next = gone->next;
        SOMFree( gone );
        gone = next;
    }
}

WPObject *wrp_wps_lookup( HOBJECT h )
{
    WPObject *obj;
    DosEnterCritSec();
    obj = lookup_locked( h );
    DosExitCritSec();
    return( obj );
}

BOOL wrp_wps_each_awake_locked( BOOL ( *f )( WPObject *, void * ), void *arg )
{
    WrpWpAwake *a;
    for( a = awake; a; a = a->next ) if( !f( a->obj, arg ) ) return( FALSE );
    return( TRUE );
}

ULONG wrp_wps_lock_count( WPObject *obj )
{
    return( WPObjectGetData( obj )->locks );
}

TID wrp_wps_this_thread( void )
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks( &tib, &pib );
    return( tib && tib->tib_ptib2 ? tib->tib_ptib2->tib2_ultid : 0 );
}

void wrp_wps_mark_ready( WPObject *obj )
{
    WrpWpAwake *a;
    DosEnterCritSec();
    for( a = awake; a; a = a->next ) if( a->obj == obj ) a->ready = TRUE;
    DosExitCritSec();
}

/* The awake object of handle h, locked before another thread can free it
 * (wpclsQueryObject; ADR-0191 rule 8), once it is ready: one another
 * thread is still awakening is waited for (at most WAIT_STEPS). 0 when
 * none is listed, or the wait ran out. */
static WPObject *lookup_and_lock( HOBJECT h )
{
    ULONG step;
    TID   me = wrp_wps_this_thread();
    for( step = 0; step < WAIT_STEPS; step++ ) {
        WrpWpAwake *a;
        WPObject   *obj = 0;
        BOOL        listed = FALSE;
        DosEnterCritSec();
        for( a = awake; a && !listed; a = a->next ) {
            if( a->handle == h ) {
                listed = TRUE;
                /* One being freed is waited for too: once it is gone the
                 * handle is no longer listed. */
                if( ( a->ready || a->maker == me ) && !WPObjectGetData( a->obj )->dying ) {
                    obj = a->obj;
                    hold_locked( obj );
                }
            }
        }
        DosExitCritSec();
        if( !listed || obj ) return( obj );
        DosSleep( WAIT_STEP_MS );
    }
    return( 0 );
}

SOM_Scope void SOMLINK wpobj_somDefaultInit( WPObject *somSelf, somInitCtrl *ctrl )
{
    SOM_InitBegin( ctrl, _WPObject );
    _wpInitData( somSelf );
    SOM_InitEnd();
}

SOM_Scope void SOMLINK wpobj_somDestruct( WPObject *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    SOM_DestructBegin( ctrl, doFree, _WPObject );
    /* Its views, pickers and handle go before any class's wpUnInitData
     * runs: those run from the most derived class down, so WPObject's own
     * part came last, after a folder had let its list and path go (a
     * dormant folder's view then lost its icon positions), and an awake
     * object could still be found half taken down (code review
     * 2026-12-12). WPObject's wpUnInitData does them again for an object
     * uninitialized without somDestruct: nothing is left then. */
    close_views( somSelf, TRUE );
    destroy_views( somSelf );
    wrp_wps_forget_view_object( somSelf );
    wrp_wps_close_pickers( somSelf );
    wrp_wps_unregister( somSelf );
    live_remove( somSelf );
    /* Out of every list now that no list takes it again (add_item lists
     * only live objects), with no call on a folder that may be gone. */
    wrp_wps_unlist_everywhere( somSelf );
    _wpUnInitData( somSelf );
    WRP_WPS_CHECK( "an object's teardown (wpUnInitData)" );
    SOM_DestructEnd( ctrl, doFree );
}

/* ---- M_WPObject ---- */

SOM_Scope WPObject *SOMLINK wpobjM_wpclsNew( M_WPObject *somSelf, PSZ pszTitle, PSZ pszSetupEnv,
                                             WPFolder *Folder, BOOL fLock )
{
    WPObject *obj;
    PSZ       title;
    /* No object of WPObject itself (the Reference). */
    if( (SOMClass *)somSelf == _WPObject ) return( 0 );
    if( !( obj = (WPObject *)_somNew( somSelf ) ) ) return( 0 );
    WPObjectGetData( obj )->folder = Folder;
    title = ( pszTitle && *pszTitle ) ? pszTitle : _wpclsQueryTitle( somSelf );
    if( title && !_wpSetTitle( obj, title ) ) { _wpFree( obj ); return( 0 ); }
    if( fLock ) _wpLockObject( obj );
    if( !_wpSetupOnce( obj, pszSetupEnv ? pszSetupEnv : (PSZ)"" ) ) { _wpFree( obj ); return( 0 ); }
    WPObjectGetData( obj )->initialized = TRUE;
    return( obj );
}

ULONG wrp_wps_class_help( ULONG panel, PULONG pid, PSZ library )
{
    if( !pid || !library ) return( FALSE );
    *pid = panel;
    strcpy( library, WRP_WPS_HELP_LIBRARY );
    return( TRUE );
}

SOM_Scope ULONG SOMLINK wpobjM_wpclsQueryDefaultHelp( M_WPObject *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_OBJECT, HelpPanelId, HelpLibrary ) );
}

/* The class's name. */
SOM_Scope PSZ SOMLINK wpobjM_wpclsQueryTitle( M_WPObject *somSelf )
{
    return( _somGetName( somSelf ) );
}

SOM_Scope ULONG SOMLINK wpobjM_wpclsQueryStyle( M_WPObject *somSelf )
{
    (void)somSelf;
    return( 0 );
}

SOM_Scope ULONG SOMLINK wpobjM_wpclsQueryDefaultView( M_WPObject *somSelf )
{
    (void)somSelf;
    return( OPEN_SETTINGS );
}

SOM_Scope void SOMLINK wpobjM_wpclsInitData( M_WPObject *somSelf )
{
    (void)somSelf;
}

SOM_Scope void SOMLINK wpobjM_wpclsUnInitData( M_WPObject *somSelf )
{
    (void)somSelf;
}

SOM_Scope WPObject *SOMLINK wpobjM_wpclsQueryObject( M_WPObject *somSelf, HOBJECT hObject )
{
    WPObject *obj;
    (void)somSelf;
    if( !hObject ) return( 0 );
    /* A file object's handle: the object of the path it was given for
     * (WinQueryObjectPath), locked by wpclsQueryObjectFromPath. */
    if( ( hObject >> 16 ) == WRP_WPS_FILE_HANDLE_CLASS ) {
        char path[CCHMAXPATH];
        if( !WinQueryObjectPath( hObject, path, sizeof( path ) ) ) return( 0 );
        return( _wpclsQueryObjectFromPath( _WPFileSystem, path ) );
    }
    /* Locked, as the Reference says: the caller unlocks it. An awake one
     * is locked as it is found. */
    if( ( obj = lookup_and_lock( hObject ) ) ) {
        wrp_wps_apply_pending( obj );
        return( obj );
    }
    obj = wrp_wps_awaken( hObject );
    if( obj ) _wpLockObject( obj );
    /* Another thread awakening it at the same time listed its own first:
     * that one, once ready (round four: this returned NULL). */
    else if( ( obj = lookup_and_lock( hObject ) ) ) wrp_wps_apply_pending( obj );
    return( obj );
}

/* A path's folder (wpclsQueryObjectFromPath) or an object ID's
 * (wpclsQueryObject); NULL when it is not a folder. Locked only when asked. */
SOM_Scope WPFolder *SOMLINK wpobjM_wpclsQueryFolder( M_WPObject *somSelf, PSZ pLocation, BOOL fLock )
{
    WPObject *obj;
    if( !pLocation || !*pLocation ) return( 0 );
    obj = pLocation[0] == '<' ? _wpclsQueryObject( somSelf, WinQueryObject( pLocation ) )
                              : _wpclsQueryObjectFromPath( _WPFileSystem, pLocation );
    /* A system folder (the desktop too) is made the first time it is asked for. */
    if( !obj && pLocation[0] == '<' && ( obj = wrp_wps_make_system_folder( pLocation ) ) ) _wpLockObject( obj );
    if( !obj ) return( 0 );
    if( !_somIsA( obj, _WPFolder ) ) { _wpUnlockObject( obj ); return( 0 ); }
    if( !fLock ) _wpUnlockObject( obj );
    return( (WPFolder *)obj );
}

SOM_Scope void SOMLINK wpobjM_somDefaultInit( M_WPObject *somSelf, somInitCtrl *ctrl )
{
    SOM_InitBegin( ctrl, _M_WPObject );
    _wpclsInitData( somSelf );
    SOM_InitEnd();
}

/* ---- WPObject: views and the in-use list ---- */

/* The VIEWITEM after a USAGE_OPENVIEW item. */
#define VIEW_OF( u ) ( (PVIEWITEM)( (PUSEITEM)( u ) + 1 ) )

/* The open view `view`, or NULL. */
static PUSEITEM open_view( WPObject *somSelf, ULONG view )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        if( VIEW_OF( u )->view == view ) return( u );
    }
    return( NULL );
}

/* In-use emphasis on (or off) for every record of the object. */
static void in_use( WPObject *somSelf, BOOL on )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, u ) ) != NULL ) {
        PRECORDITEM r = (PRECORDITEM)( u + 1 );
        WinSendMsg( r->hwndCnr, CM_SETRECORDEMPHASIS, MPFROMP( r->pRecord ), MPFROM2SHORT( on, CRA_INUSE ) );
    }
}

/* A view to open: OPEN_DEFAULT is the object's default view. */
static ULONG resolve_view( WPObject *somSelf, ULONG view )
{
    return( view == OPEN_DEFAULT ? _wpQueryDefaultView( somSelf ) : view );
}

SOM_Scope HWND SOMLINK wpobj_wpOpen( WPObject *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    ULONG view = resolve_view( somSelf, ulView );
    /* A class's own default view: ask the class's wpOpen for it. */
    if( ulView == OPEN_DEFAULT && view != OPEN_DEFAULT ) return( _wpOpen( somSelf, hwndCnr, view, param ) );
    /* WPObject's own view: the Settings notebook (ADR-0144). */
    if( view == OPEN_SETTINGS ) return( wrp_wps_open_settings( somSelf ) );
    return( NULLHANDLE );
}

SOM_Scope HWND SOMLINK wpobj_wpViewObject( WPObject *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    ULONG    view = resolve_view( somSelf, ulView );
    PUSEITEM u = open_view( somSelf, view );
    if( u && _wpQueryConcurrentView( somSelf ) != CCVIEW_ON && _wpSwitchTo( somSelf, view ) ) {
        return( (HWND)VIEW_OF( u )->handle );
    }
    return( _wpOpen( somSelf, hwndCnr, view, param ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpSwitchTo( WPObject *somSelf, ULONG View )
{
    PUSEITEM u = open_view( somSelf, View );
    HWND     frame;
    if( !u ) return( FALSE );
    frame = (HWND)VIEW_OF( u )->handle;
    return( WinSetWindowPos( frame, HWND_TOP, 0, 0, 0, 0, SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE ) );
}

/* The open views (but WPProgram's running programs, whose handles are
 * HAPPs, when keep_running), counted; their frames in frames[], at most
 * MAX_CLOSE. */
#define MAX_CLOSE 64
static int list_views( WPObject *somSelf, BOOL keep_running, HWND frames[MAX_CLOSE] )
{
    int      n = 0, count = 0;
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        if( keep_running && VIEW_OF( u )->view == OPEN_RUNNING ) continue;
        if( n < MAX_CLOSE ) frames[n++] = (HWND)VIEW_OF( u )->handle;
        count++;
    }
    return( count );
}

/* The open views' frames first: a view removes itself as it closes. Again
 * while that closes some (more than MAX_CLOSE views); a view that will not
 * close stays open. */
static void close_views( WPObject *somSelf, BOOL keep_running )
{
    HWND frames[MAX_CLOSE];
    int  count = list_views( somSelf, keep_running, frames ), before, i;
    do {
        for( i = 0; i < count && i < MAX_CLOSE; i++ ) WinSendMsg( frames[i], WM_CLOSE, 0, 0 );
        before = count;
        count = list_views( somSelf, keep_running, frames );
    } while( count > 0 && count < before );
}

/* The views still open after close_views (they refused WM_CLOSE),
 * destroyed: the object goes, and their window words name it. */
static void destroy_views( WPObject *somSelf )
{
    HWND frames[MAX_CLOSE];
    int  n = list_views( somSelf, TRUE, frames ), i;
    /* A view on another thread cannot be destroyed from here: it forgets
     * the object now and its own thread destroys it (ADR-0191 rule 8). */
    for( i = 0; i < n && i < MAX_CLOSE; i++ ) {
        if( !WinDestroyWindow( frames[i] ) ) wrp_wps_close_view_later( frames[i] );
    }
}

SOM_Scope BOOL SOMLINK wpobj_wpClose( WPObject *somSelf )
{
    close_views( somSelf, FALSE );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpobj_wpRegisterView( WPObject *somSelf, HWND hwndFrame, PSZ pszViewTitle )
{
    char  text[WP_MAX_TITLE * 2 + 4];
    PSZ   title = wrp_wps_shown_title( somSelf );
    size_t n = title ? strlen( title ) : 0;
    if( !hwndFrame ) return( FALSE );
    memcpy( text, title ? title : "", n );
    if( pszViewTitle && *pszViewTitle ) {
        size_t v = strlen( pszViewTitle );
        if( v > WP_MAX_TITLE ) v = WP_MAX_TITLE;
        memcpy( text + n, " - ", 3 );
        memcpy( text + n + 3, pszViewTitle, v );
        n += 3 + v;
    }
    text[n] = '\0';
    /* Every view's frame known to libwps, a program's own class's too, so
     * a free on another thread reaches it (ADR-0191 rule 8, round four);
     * not the desktop's, which stays as it is. */
    if( !wrp_wps_is_desktop_view( hwndFrame ) ) wrp_wps_view_frame( somSelf, hwndFrame );
    return( WinSetWindowText( hwndFrame, text ) );
}

SOM_Scope BOOL SOMLINK wpobj_wpAddToObjUseList( WPObject *somSelf, PUSEITEM pUseItem )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    PUSEITEM     *link = (PUSEITEM *)&_useList;
    BOOL          first_view;
    if( !pUseItem ) return( FALSE );
    first_view = pUseItem->type == USAGE_OPENVIEW && !_wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL );
    /* At the end, so the list keeps the order items came in. */
    while( *link ) {
        if( *link == pUseItem ) return( FALSE );
        link = &( *link )->pNext;
    }
    pUseItem->pNext = NULL;
    *link = pUseItem;
    if( first_view ) in_use( somSelf, TRUE );
    else if( pUseItem->type == USAGE_RECORD && _wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL ) ) {
        PRECORDITEM r = (PRECORDITEM)( pUseItem + 1 );
        WinSendMsg( r->hwndCnr, CM_SETRECORDEMPHASIS, MPFROMP( r->pRecord ), MPFROM2SHORT( TRUE, CRA_INUSE ) );
    }
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpobj_wpDeleteFromObjUseList( WPObject *somSelf, PUSEITEM pUseItem )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    PUSEITEM     *link = (PUSEITEM *)&_useList;
    while( *link && *link != pUseItem ) link = &( *link )->pNext;
    if( !*link ) return( FALSE );
    *link = pUseItem->pNext;
    pUseItem->pNext = NULL;
    if( pUseItem->type == USAGE_OPENVIEW && !_wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL ) ) {
        in_use( somSelf, FALSE );
    }
    return( TRUE );
}

SOM_Scope PUSEITEM SOMLINK wpobj_wpFindUseItem( WPObject *somSelf, ULONG type, PUSEITEM pCurrentItem )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    PUSEITEM      u = pCurrentItem ? pCurrentItem->pNext : (PUSEITEM)_useList;
    while( u && u->type != type ) u = u->pNext;
    return( u );
}

SOM_Scope ULONG SOMLINK wpobj_wpQueryConcurrentView( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->concurrentView );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetConcurrentView( WPObject *somSelf, ULONG ulCCView )
{
    if( ulCCView != CCVIEW_DEFAULT && ulCCView != CCVIEW_ON && ulCCView != CCVIEW_OFF ) return( FALSE );
    WPObjectGetData( somSelf )->concurrentView = ulCCView;
    CHANGED( somSelf );
    return( TRUE );
}

/* ---- WPObject: icons ---- */

SOM_Scope BOOL SOMLINK wpobj_wpSetIcon( WPObject *somSelf, HPOINTER hptrNewIcon )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    if( _icon && _icon != hptrNewIcon && ( _style & OBJSTYLE_NOTDEFAULTICON ) ) WinDestroyPointer( _icon );
    _icon = hptrNewIcon;
    refresh_records( somSelf, CMA_ERASE );
    return( TRUE );
}

SOM_Scope HPOINTER SOMLINK wpobj_wpQueryIcon( WPObject *somSelf )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    return( _icon ? _icon : _wpclsQueryIcon( (M_WPObject *)_somGetClass( somSelf ) ) );
}

SOM_Scope HPOINTER SOMLINK wpobjM_wpclsQueryIcon( M_WPObject *somSelf )
{
    (void)somSelf;
    return( WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE ) );
}

HPOINTER wrp_wps_own_icon( WPObject *obj )
{
    return( WPObjectGetData( obj )->icon );
}

/* The library's icons this process has made, by name. */
static struct { const char *name; HPOINTER icon; } library_icons[WRP_WPS_MAX_ICONS];
static ULONG library_count;

/* Threads of the process may ask at once: the table is changed only in a
 * critical section (code review 2026-12-05). */
HPOINTER wrp_wps_library_icon( const char *name, ULONG sptr )
{
    ULONG    i;
    HPOINTER h = NULLHANDLE;
    DosEnterCritSec();
    for( i = 0; i < library_count && !h; i++ )
        if( strcmp( library_icons[i].name, name ) == 0 ) h = library_icons[i].icon;
    if( !h && library_count < WRP_WPS_MAX_ICONS && ( h = WrpLoadIcon( (PCSZ)name, 0 ) ) != NULLHANDLE ) {
        library_icons[library_count].name = name;
        library_icons[library_count++].icon = h;
    }
    DosExitCritSec();
    return( h ? h : WinQuerySysPointer( HWND_DESKTOP, sptr, FALSE ) );
}

BOOL wrp_wps_is_package( const char *file )
{
    const char *dot = strrchr( file, '.' );
    return( dot && !strchr( dot, '\\' ) && stricmp( dot + 1, "WAP" ) == 0 );
}

/* Icons read from files, by path, kept for the process (never destroyed):
 * a file without one is kept too, so it is not read again at each paint. */
struct icon_entry { char *path; HPOINTER icon; };

/* Icons kept per file: `room` entries (static: kept without allocating in
 * the critical section), of which at most `max_icons` hold a pointer.
 * Kept pointers are never destroyed, as views may still draw them, so a
 * file past `max_icons` is kept as having none (the class's or type's
 * icon), not read again at each paint (code review 2026-12-14). */
struct icon_cache {
    struct icon_entry *entries;
    ULONG              room, count, icons, max_icons;
};

/* Whether `file` is in `c`, its icon in *h. */
static BOOL icon_cached( struct icon_cache *c, const char *file, HPOINTER *h )
{
    ULONG i;
    BOOL  known = FALSE;
    DosEnterCritSec();
    for( i = 0; i < c->count && !known; i++ )
        if( stricmp( c->entries[i].path, file ) == 0 ) { *h = c->entries[i].icon; known = TRUE; }
    DosExitCritSec();
    return( known );
}

/* Icon `h` of `file` kept in `c`, and the icon to show given back: `h`,
 * or NULLHANDLE (and `h` destroyed) when `c` holds `max_icons` pointers
 * already. When `c` is full or memory runs out, nothing is kept and `h`
 * destroyed, as each paint would make another (2026-12-14). */
static HPOINTER icon_keep( struct icon_cache *c, const char *file, HPOINTER h )
{
    char    *path = malloc( strlen( file ) + 1 );
    BOOL     kept = FALSE;
    HPOINTER shown = h;
    if( path ) {
        strcpy( path, file );
        DosEnterCritSec();
        if( c->count < c->room ) {
            if( h && c->icons >= c->max_icons ) shown = NULLHANDLE;
            c->entries[c->count].path = path;
            c->entries[c->count++].icon = shown;
            if( shown ) c->icons++;
            kept = TRUE;
        }
        DosExitCritSec();
    }
    if( !kept ) { free( path ); shown = NULLHANDLE; }
    if( h && shown != h ) WinDestroyPointer( h );
    return( shown );
}

/* The packages and programs whose icons this process has asked for. */
static struct icon_entry package_entries[WRP_WPS_MAX_ICONS], program_entries[WRP_WPS_MAX_PROGRAMS];
static struct icon_cache package_icons = { package_entries, WRP_WPS_MAX_ICONS, 0, 0, WRP_WPS_MAX_ICONS };
static struct icon_cache program_icons = { program_entries, WRP_WPS_MAX_PROGRAMS, 0, 0, WRP_WPS_MAX_PROGRAM_ICONS };

HPOINTER wrp_wps_package_icon( const char *file )
{
    HPOINTER h = NULLHANDLE;
    if( !wrp_wps_is_package( file ) ) return( NULLHANDLE );
    if( icon_cached( &package_icons, file, &h ) ) return( h );
    /* Asked outside the critical section: it reads the package. */
    return( icon_keep( &package_icons, file, WrpLoadPackageIcon( (PCSZ)file, 0 ) ) );
}

HPOINTER wrp_wps_program_icon( const char *file )
{
    const char *dot = strrchr( file, '.' );
    HPOINTER    h = NULLHANDLE;
    if( !dot || strchr( dot, '\\' ) || stricmp( dot + 1, "EXE" ) != 0 ) return( NULLHANDLE );
    if( icon_cached( &program_icons, file, &h ) ) return( h );
    /* Asked outside the critical section: it reads the program's file. */
    return( icon_keep( &program_icons, file, WrpLoadModuleIcon( (PCSZ)file, 0 ) ) );
}

HAPP wrp_wps_start_package( const char *file )
{
    PROGDETAILS pd;
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = PROG_DEFAULT;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszExecutable = (PSZ)file;
    return( WinStartApp( NULLHANDLE, &pd, NULL, NULL, SAF_INSTALLEDCMDLINE ) );
}

/* File types by extension and their Breeze icons (Warpine's table). */
static const struct { const char *ext, *icon; } file_icons[] = {
    { "WAP", "application-x-executable" },
    { "TXT", "text-plain" },         { "LOG", "text-x-log" },          { "INI", "text-plain" },
    { "ASM", "text-plain" },         { "C", "text-x-csrc" },           { "H", "text-x-chdr" },
    { "CPP", "text-x-c++src" },      { "CC", "text-x-c++src" },        { "CXX", "text-x-c++src" },
    { "HPP", "text-x-c++hdr" },      { "RS", "text-rust" },            { "PY", "text-x-python" },
    { "CMD", "application-x-shellscript" }, { "BAT", "application-x-shellscript" },
    { "REX", "application-x-shellscript" }, { "MAK", "text-x-makefile" },
    { "HTM", "text-html" },          { "HTML", "text-html" },          { "XML", "text-xml" },
    { "MD", "text-markdown" },       { "CSV", "text-csv" },            { "JSON", "application-json" },
    { "RTF", "text-rtf" },           { "PDF", "application-pdf" },     { "PS", "application-postscript" },
    { "PNG", "image-png" },          { "JPG", "image-jpeg" },          { "JPEG", "image-jpeg" },
    { "GIF", "image-gif" },          { "BMP", "image-bmp" },           { "ICO", "image-x-ico" },
    { "SVG", "image-svg+xml" },      { "WAV", "audio-x-wav" },         { "MP3", "audio-mpeg" },
    { "MID", "audio-midi" },         { "ZIP", "application-zip" },     { "GZ", "application-x-gzip" },
    { "TAR", "application-x-tar" },  { "EXE", "application-x-executable" },
    { "COM", "application-x-ms-dos-executable" }, { "DLL", "application-x-sharedlib" },
    { "OBJ", "application-x-object" }, { "LIB", "application-x-archive" }, { "HLP", "help-contents" },
    { "INF", "help-contents" },      { "WAP", "application-x-executable" },
};

/* The predefined .TYPE values (IBM's Control Program Programming Guide,
 * "The .TYPE Standard Extended Attribute"; case is significant) and their
 * Breeze icons (Warpine's choice). */
static const struct { const char *type, *icon; } type_icons[] = {
    { "Plain Text", "text-plain" },             { "OS/2 Command File", "application-x-shellscript" },
    { "DOS Command File", "application-x-shellscript" }, { "Executable", "application-x-executable" },
    { "Metafile", "image-x-generic" },          { "Bit map", "image-bmp" },
    { "Icon", "image-x-ico" },                  { "Binary Data", "application-octet-stream" },
    { "Dynamic Link Library", "application-x-sharedlib" }, { "C Code", "text-x-csrc" },
    { "Pascal Code", "text-x-pascal" },         { "BASIC Code", "text-x-generic" },
    { "COBOL Code", "text-x-generic" },         { "FORTRAN Code", "text-x-fortran" },
    { "Assembler Code", "text-x-generic" },     { "Library", "application-x-archive" },
    { "Resource File", "text-x-generic" },      { "Object Code", "application-x-object" },
};

const char *wrp_wps_known_type( ULONG i )
{
    return( i < sizeof( type_icons ) / sizeof( type_icons[0] ) ? type_icons[i].type : NULL );
}

const char *wrp_wps_type_icon_name( const char *types )
{
    const char *at = types;
    ULONG       i, len;
    while( at && *at ) {
        const char *end = strchr( at, '\n' );
        len = end ? (ULONG)( end - at ) : (ULONG)strlen( at );
        for( i = 0; i < sizeof( type_icons ) / sizeof( type_icons[0] ); i++ )
            if( strlen( type_icons[i].type ) == len && memcmp( at, type_icons[i].type, len ) == 0 )
                return( type_icons[i].icon );
        at = end ? end + 1 : NULL;
    }
    return( NULL );
}

const char *wrp_wps_file_icon_name( const char *name )
{
    const char *dot = strrchr( name, '.' );
    ULONG       i;
    if( !dot || !dot[1] || strchr( dot, '\\' ) ) return( NULL );
    for( i = 0; i < sizeof( file_icons ) / sizeof( file_icons[0] ); i++ )
        if( stricmp( dot + 1, file_icons[i].ext ) == 0 ) return( file_icons[i].icon );
    return( NULL );
}

/* ---- WPObject: copying and moving ---- */

/* Give `to` the state of `from` (wpSaveState, then wpRestoreState on the
 * copy), without the object ID (IDs are unique) and deletable and movable
 * (the Reference: a copy always is); then saved. */
BOOL wrp_wps_copy_state( WPObject *from, WPObject *to )
{
    WPObjectData  *t = WPObjectGetData( to );
    unsigned char *buf;
    ULONG          n;
    BOOL           ok;
    WrpWpSaved   **id;
    if( !_wpSaveState( from ) ) return( FALSE );
    n = wrp_wps_store_write( from, 0, 0 );
    if( !( buf = (unsigned char *)SOMMalloc( n ) ) ) return( FALSE );
    wrp_wps_store_write( from, buf, n );
    ok = wrp_wps_store_read( to, buf, n );
    SOMFree( buf );
    if( !ok ) return( FALSE );
    if( *( id = find_saved( t, WPOBJ_CLASS, WPOBJ_KEY_OBJECTID ) ) ) {
        WrpWpSaved *s = *id;
        *id = s->next;
        SOMFree( s->cls );
        SOMFree( s );
    }
    if( t->objectID ) { SOMFree( t->objectID ); t->objectID = 0; }
    if( !_wpRestoreState( to, 0 ) ) return( FALSE );
    _wpSetStyle( to, _wpQueryStyle( to ) & ~( OBJSTYLE_NODELETE | OBJSTYLE_NOMOVE ) );
    return( _wpSaveImmediate( to ) );
}

SOM_Scope WPObject *SOMLINK wpobj_wpCopyObject( WPObject *somSelf, WPFolder *Folder, BOOL fLock )
{
    WPObject *copy;
    if( _wpQueryStyle( somSelf ) & OBJSTYLE_NOCOPY ) return( 0 );
    copy = _wpclsNew( (M_WPObject *)_somGetClass( somSelf ), _wpQueryTitle( somSelf ), "", Folder, FALSE );
    if( !copy ) return( 0 );
    if( !wrp_wps_copy_state( somSelf, copy ) ) { _wpFree( copy ); return( 0 ); }
    if( Folder ) _wpAddToContent( Folder, copy );
    if( fLock ) _wpLockObject( copy );
    return( copy );
}

SOM_Scope BOOL SOMLINK wpobj_wpMoveObject( WPObject *somSelf, WPFolder *Folder )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    if( !Folder || ( _style & OBJSTYLE_NOMOVE ) ) return( FALSE );
    /* Out of its old list, its folder set and into the new list in one
     * critical section: a populate on another thread lists it once. */
    wrp_wps_move_content( Folder, somSelf, FALSE );
    return( TRUE );
}

/* ---- WPObject: direct manipulation ---- */

/* The DRAGITEM type of an object (the Reference's DRT_UNKNOWN). */
static const char drag_type_unknown[] = "Unknown";

/* The object as a dragged item: ulItemID its drag record, from which
 * OBJECT_FROM_PREC gives the object (the Workplace Shell Programming
 * Guide's "Direct Manipulation"; good in this process only, see
 * wrp_wps_drag_object), rendered as <DRM_OBJECT,DRF_OBJECT>,
 * titled by its title; movable and copyable as its style allows. */
SOM_Scope BOOL SOMLINK wpobj_wpFormatDragItem( WPObject *somSelf, PDRAGITEM pdrgItem )
{
    ULONG style = _wpQueryStyle( somSelf );
    if( !pdrgItem ) return( FALSE );
    /* In the SOM heap: below 4 GB in a WE program too. */
    if( !( pdrgItem->ulItemID = drag_record_of( somSelf ) ) ) return( FALSE );
    pdrgItem->hstrType = DrgAddStrHandle( (PSZ)drag_type_unknown );
    pdrgItem->hstrRMF = DrgAddStrHandle( "<DRM_OBJECT,DRF_OBJECT>" );
    pdrgItem->hstrContainerName = NULLHANDLE;
    pdrgItem->hstrSourceName = DrgAddStrHandle( _wpQueryTitle( somSelf ) );
    pdrgItem->hstrTargetName = NULLHANDLE;
    pdrgItem->fsSupportedOps = ( style & OBJSTYLE_NOMOVE ? 0 : DO_MOVEABLE ) | ( style & OBJSTYLE_NOCOPY ? 0 : DO_COPYABLE );
    return( TRUE );
}

/* Nothing can be dropped on a plain object. */
SOM_Scope MRESULT SOMLINK wpobj_wpDragOver( WPObject *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    (void)somSelf; (void)hwndCnr; (void)pdrgInfo;
    return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
}

SOM_Scope MRESULT SOMLINK wpobj_wpDrop( WPObject *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    (void)somSelf; (void)hwndCnr; (void)pdrgInfo; (void)pdrgItem;
    return( (MRESULT)RC_DROP_ERROR );
}

SOM_Scope BOOL SOMLINK wpobj_wpDraggedOverObject( WPObject *somSelf, WPObject *DraggedOverObject )
{
    (void)somSelf; (void)DraggedOverObject;
    return( FALSE );
}

SOM_Scope BOOL SOMLINK wpobj_wpDroppedOnObject( WPObject *somSelf, WPObject *DroppedOnObject )
{
    (void)somSelf; (void)DroppedOnObject;
    return( FALSE );
}

/* Whether drag `pdrgInfo` did not start in this process (its source
 * window's process, or none known). */
static BOOL drag_from_elsewhere( PDRAGINFO pdrgInfo )
{
    PID  pid;
    TID  tid;
    PPIB ppib;
    PTIB ptib;
    if( DosGetInfoBlocks( &ptib, &ppib ) != NO_ERROR ) return( TRUE );
    return( !WinQueryWindowProcess( pdrgInfo->hwndSource, &pid, &tid ) || pid != ppib->pib_ulpid );
}

/* The handle an abstract object's item names (WRP_WPS_DRAG_HANDLE), or 0. */
static HOBJECT drag_handle( PDRAGITEM pdrgItem )
{
    char   name[WRP_WPS_DRAG_HANDLE_LEN], *end;
    size_t k = sizeof( WRP_WPS_DRAG_HANDLE ) - 1;
    ULONG  h;
    if( !pdrgItem->hstrContainerName || !DrgQueryStrName( pdrgItem->hstrContainerName, sizeof( name ), name ) ) return( 0 );
    if( strncmp( name, WRP_WPS_DRAG_HANDLE, k ) != 0 || strlen( name + k ) != 8 ) return( 0 );
    h = strtoul( name + k, &end, 16 );
    return( *end ? 0 : (HOBJECT)h );
}

/* An abstract object's item from another process (a file's crosses by
 * its path and moves as before). */
BOOL wrp_wps_drag_is_foreign( PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    return( pdrgInfo && pdrgItem && DrgVerifyRMF( pdrgItem, "DRM_OBJECT", "DRF_OBJECT" ) && drag_handle( pdrgItem )
            && drag_from_elsewhere( pdrgInfo ) );
}

/* The object a dragged item stands for: a <DRM_OBJECT,DRF_OBJECT> item
 * whose drag started in this process (its ulItemID an object's drag record here), or
 * from another process an abstract object's, by the handle it names
 * (round eight S8), or a <DRM_OS2FILE,...> item from anywhere (the file
 * system object of its container and source names); awakened: *awoken
 * set, the caller unlocks it when done; NULL for any other. */
WPObject *wrp_wps_drag_object( PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem, BOOL *awoken )
{
    PID   pid, mine;
    TID   tid;
    PPIB  ppib;
    PTIB  ptib;
    char  dir[CCHMAXPATH], name[CCHMAXPATH], path[CCHMAXPATH];
    ULONG n;
    *awoken = FALSE;
    if( !pdrgInfo || !pdrgItem ) return( NULL );
    if( wrp_wps_drag_is_foreign( pdrgInfo, pdrgItem ) ) {
        HOBJECT   h = drag_handle( pdrgItem );
        WPObject *obj = h ? _wpclsQueryObject( _WPObject, h ) : NULL;
        if( obj ) {
            *awoken = TRUE;
            return( obj );
        }
    } else if( pdrgItem->ulItemID && DrgVerifyRMF( pdrgItem, "DRM_OBJECT", "DRF_OBJECT" )
               && DosGetInfoBlocks( &ptib, &ppib ) == NO_ERROR ) {
        mine = ppib->pib_ulpid;
        /* The item names an object by its drag record: used only while
         * that object is awake, and locked for the caller (ADR-0191 rule
         * 8). An object made since at its address has another record. */
        if( WinQueryWindowProcess( pdrgInfo->hwndSource, &pid, &tid ) && pid == mine ) {
            WPObject *obj = lock_drag_record( pdrgItem->ulItemID );
            if( !obj ) return( NULL );
            *awoken = TRUE;
            return( obj );
        }
    }
    if( !DrgVerifyRMF( pdrgItem, "DRM_OS2FILE", NULL ) ) return( NULL );
    if( !DrgQueryStrName( pdrgItem->hstrContainerName, sizeof( dir ), dir ) ) return( NULL );
    if( !DrgQueryStrName( pdrgItem->hstrSourceName, sizeof( name ), name ) ) return( NULL );
    n = (ULONG)strlen( dir );
    if( n + strlen( name ) + 2 > sizeof( path ) ) return( NULL );
    strcpy( path, dir );
    if( n && path[n - 1] != '\\' ) strcat( path, "\\" );
    strcat( path, name );
    {
        WPObject *obj = _wpclsQueryObjectFromPath( _WPFileSystem, path );
        *awoken = obj != NULL;
        return( obj );
    }
}

/* ---- WPObject: pop-up menus ---- */

/* The standard items WPObject's menu has, as far as their actions exist:
 * Open; Help (a conditional cascade: Help index, and General help, its
 * default, the object's default panel, ADR-0143); Copy, Move and Create
 * shadow (a folder picker, wppick.c); Print, for a class whose
 * wpFilterPopupMenu adds it (a plain text file's, round nine S4); Delete;
 * and, while a view is open, Close. */
static const struct { ULONG ctxt; ULONG id; const char *text; } std_items[] = {
    { CTXT_OPEN,   WPMENUID_OPEN,         "~Open" },
    { CTXT_SETTINGS, WPMENUID_PROPERTIES, "~Settings" },
    { CTXT_HELP,   WPMENUID_HELP,         "~Help" },
    { CTXT_COPY,   WPMENUID_COPY,         "~Copy..." },
    { CTXT_MOVE,   WPMENUID_MOVE,         "~Move..." },
    { CTXT_LINK,   WPMENUID_CREATESHADOW, "Create ~shadow..." },
    { CTXT_PRINT,  WPMENUID_PRINT,        "~Print" },
    { CTXT_DELETE, WPMENUID_DELETE,       "~Delete" },
    { CTXT_CLOSE,  WPMENUID_CLOSE,        "C~lose" },
};

/* An item with a text as it is: another module's. */
static BOOL insert_item_as_is( HWND menu, SHORT pos, ULONG id, USHORT style, HWND sub, const char *text )
{
    MENUITEM mi;
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = pos;
    mi.afStyle = style;
    mi.id = (USHORT)id;
    mi.hwndSubMenu = sub;
    return( (SHORT)SHORT1FROMMR( WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( text ) ) ) != (SHORT)MIT_ERROR );
}

/* An item with one of the classes' texts, in the user's language. */
static BOOL insert_item( HWND menu, SHORT pos, ULONG id, USHORT style, HWND sub, const char *text )
{
    return( insert_item_as_is( menu, pos, id, style, sub, TR( text ) ) );
}

/* A submenu of `items` (id, text) for item `id` of `menu`. */
static void insert_submenu( HWND menu, ULONG id, const char *text, const ULONG *ids, const char *const *texts, int n )
{
    HWND sub = WinCreateMenu( menu, NULL );
    int  i;
    if( !sub ) return;
    for( i = 0; i < n; i++ ) insert_item( sub, MIT_END, ids[i], MIS_TEXT, NULLHANDLE, texts[i] );
    insert_item( menu, MIT_END, id, MIS_TEXT | MIS_SUBMENU, sub, text );
}

/* The Help item: a conditional cascade of Help index, General help (the
 * default), Using help and Keys help (the Reference's menu ID lists name
 * the items; the last two are panels of Warpine's own WPHELP.HLP, round
 * five). Choosing the row chooses General help. */
static const ULONG       help_ids[] = { WPMENUID_HELPINDEX, WPMENUID_EXTENDEDHELP, WPMENUID_HELP_FOR_HELP, WPMENUID_HELPKEYS };
static const char *const help_texts[] = { "Help ~index", "~General help", "~Using help", "~Keys help" };
#define HELP_ITEMS ( sizeof( help_ids ) / sizeof( help_ids[0] ) )

static void help_items( HWND menu )
{
    MENUITEM mi;
    insert_submenu( menu, WPMENUID_HELP, "~Help", help_ids, help_texts, (int)HELP_ITEMS );
    if( WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( WPMENUID_HELP, FALSE ), MPFROMP( &mi ) ) && mi.hwndSubMenu ) {
        WinSetWindowBits( mi.hwndSubMenu, QWL_STYLE, MS_CONDITIONALCASCADE, MS_CONDITIONALCASCADE );
        WinSendMsg( mi.hwndSubMenu, MM_SETDEFAULTITEMID, MPFROMLONG( WPMENUID_EXTENDEDHELP ), 0 );
    }
}

/* Arrange: a conditional cascade of Standard (the default, chosen with
 * the row), Grid and Selected only (round five). */
static void arrange_items( HWND menu )
{
    static const ULONG       ids[] = { WPMENUID_ARRANGE, WRP_WPS_MENUID_ARRANGE_GRID, WRP_WPS_MENUID_ARRANGE_SELECTED };
    static const char *const texts[] = { "~Standard", "~Grid", "S~elected only" };
    MENUITEM mi;
    insert_submenu( menu, WPMENUID_ARRANGE + 0x100, "~Arrange", ids, texts, 3 );
    if( WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( WPMENUID_ARRANGE + 0x100, FALSE ), MPFROMP( &mi ) ) && mi.hwndSubMenu ) {
        WinSetWindowBits( mi.hwndSubMenu, QWL_STYLE, MS_CONDITIONALCASCADE, MS_CONDITIONALCASCADE );
        WinSendMsg( mi.hwndSubMenu, MM_SETDEFAULTITEMID, MPFROMLONG( WPMENUID_ARRANGE ), 0 );
    }
}

/* A folder's open-view items (MENU_OPENVIEWPOPUP), as far as `flags` keeps
 * them: Open (its views), Refresh, Arrange, Sort, Select (all or none),
 * Close. The items and their order are Warpine's own. */
static void open_view_items( HWND menu, ULONG flags )
{
    static const ULONG       view_ids[] = { WPMENUID_ICON, WPMENUID_TREE, WPMENUID_DETAILS };
    static const char *const view_texts[] = { "~Icon view", "~Tree view", "~Details view" };
    static const ULONG       sel_ids[] = { WPMENUID_SELALL, WPMENUID_DESELALL };
    static const char *const sel_texts[] = { "Select ~all", "~Deselect all" };
    if( flags & CTXT_OPEN ) insert_submenu( menu, WPMENUID_OPEN, "~Open", view_ids, view_texts, 3 );
    if( flags & CTXT_REFRESH ) insert_item( menu, MIT_END, WPMENUID_REFRESH, MIS_TEXT, NULLHANDLE, "~Refresh" );
    if( flags & CTXT_ARRANGE ) arrange_items( menu );
    if( flags & CTXT_SORT ) insert_item( menu, MIT_END, WPMENUID_SORT, MIS_TEXT, NULLHANDLE, "~Sort" );
    if( flags & CTXT_SELECT ) insert_submenu( menu, WPMENUID_SELALL + 0x100, "Se~lect", sel_ids, sel_texts, 2 );
    if( flags & CTXT_FIND ) insert_item( menu, MIT_END, WPMENUID_FIND, MIS_TEXT, NULLHANDLE, "~Find..." );
    if( flags & CTXT_CLOSE ) insert_item( menu, MIT_END, WPMENUID_CLOSE, MIS_TEXT, NULLHANDLE, "C~lose" );
}

/* A folder's menu bar (MENU_FOLDERMENUBAR: Folder, Edit, View, Selected,
 * Help) or one of its pull-downs. The items and their order are Warpine's
 * own; the pull-downs' names are the Reference's menu types. */
static void pulldown_items( HWND menu, ULONG type )
{
    static const ULONG       view_ids[] = { WPMENUID_ICON, WPMENUID_TREE, WPMENUID_DETAILS };
    static const char *const view_texts[] = { "~Icon view", "~Tree view", "~Details view" };
    switch( type ) {
    case MENU_FOLDERPULLDOWN:
        insert_submenu( menu, WPMENUID_OPEN, "~Open as", view_ids, view_texts, 3 );
        insert_item( menu, MIT_END, WPMENUID_PROPERTIES, MIS_TEXT, NULLHANDLE, "~Settings" );
        insert_item( menu, MIT_END, WPMENUID_REFRESH, MIS_TEXT, NULLHANDLE, "~Refresh now" );
        insert_item( menu, MIT_END, WPMENUID_FIND, MIS_TEXT, NULLHANDLE, "~Find..." );
        insert_item( menu, MIT_END, WPMENUID_CLOSE, MIS_TEXT, NULLHANDLE, "C~lose" );
        break;
    case MENU_EDITPULLDOWN:
        insert_item( menu, MIT_END, WPMENUID_SELALL, MIS_TEXT, NULLHANDLE, "Select ~all" );
        insert_item( menu, MIT_END, WPMENUID_DESELALL, MIS_TEXT, NULLHANDLE, "~Deselect all" );
        break;
    case MENU_VIEWPULLDOWN:
        insert_item( menu, MIT_END, WPMENUID_ICON, MIS_TEXT, NULLHANDLE, "~Icon view" );
        insert_item( menu, MIT_END, WPMENUID_TREE, MIS_TEXT, NULLHANDLE, "~Tree view" );
        insert_item( menu, MIT_END, WPMENUID_DETAILS, MIS_TEXT, NULLHANDLE, "~Details view" );
        insert_item( menu, MIT_END, 0, MIS_SEPARATOR, NULLHANDLE, NULL );
        insert_item( menu, MIT_END, WPMENUID_SORT, MIS_TEXT, NULLHANDLE, "~Sort" );
        arrange_items( menu );
        break;
    case MENU_SELECTEDPULLDOWN: {
        /* Copy, Move and Create shadow ask one folder for every selected
         * object (round five). */
        static const ULONG ids[] = { WPMENUID_OPEN, WPMENUID_PROPERTIES, WPMENUID_COPY, WPMENUID_MOVE,
                                     WPMENUID_CREATESHADOW, WPMENUID_DELETE };
        static const char *const texts[] = { "~Open", "~Settings", "~Copy...", "~Move...", "Create ~shadow...", "~Delete" };
        size_t i;
        for( i = 0; i < sizeof( ids ) / sizeof( ids[0] ); i++ )
            insert_item( menu, MIT_END, WRP_WPS_SELECTED_BASE + ids[i], MIS_TEXT, NULLHANDLE, texts[i] );
        break;
    }
    case MENU_HELPPULLDOWN: {
        size_t i;
        for( i = 0; i < HELP_ITEMS; i++ ) insert_item( menu, MIT_END, help_ids[i], MIS_TEXT, NULLHANDLE, help_texts[i] );
        break;
    }
    }
}

BOOL wrp_wps_folder_menu( HWND menu, ULONG type )
{
    static const struct { ULONG type; const char *text; } bar[] = {
        { MENU_FOLDERPULLDOWN, "~Folder" }, { MENU_EDITPULLDOWN, "~Edit" }, { MENU_VIEWPULLDOWN, "~View" },
        { MENU_SELECTEDPULLDOWN, "~Selected" }, { MENU_HELPPULLDOWN, "~Help" },
    };
    size_t i;
    if( type != MENU_FOLDERMENUBAR ) {
        pulldown_items( menu, type );
        return( TRUE );
    }
    for( i = 0; i < sizeof( bar ) / sizeof( bar[0] ); i++ ) {
        HWND sub = WinCreateMenu( menu, NULL );
        if( !sub ) return( FALSE );
        pulldown_items( sub, bar[i].type );
        /* The pull-downs' own ids, from 0x4F00 (Warpine's own). */
        if( !insert_item( menu, MIT_END, 0x4F00 + bar[i].type, MIS_TEXT | MIS_SUBMENU, sub, bar[i].text ) ) return( FALSE );
    }
    return( TRUE );
}

void wrp_wps_popup( HWND menu )
{
    static HWND shown;
    static TID  by;
    PTIB        tib;
    PPIB        pib;
    HWND        old = NULLHANDLE;
    DosGetInfoBlocks( &tib, &pib );
    DosEnterCritSec();
    if( shown && by == tib->tib_ptib2->tib2_ultid ) old = shown;
    shown = menu;
    by = tib->tib_ptib2->tib2_ultid;
    DosExitCritSec();
    if( old && old != menu && WinIsWindow( WinQueryAnchorBlock( old ), old ) ) WinDestroyWindow( old );
}

SOM_Scope HWND SOMLINK wpobj_wpDisplayMenu( WPObject *somSelf, HWND hwndOwner, HWND hwndClient, PPOINTL ptlPopupPt,
                                            ULONG ulMenuType, ULONG ulReserved )
{
    ULONG  type = ulMenuType & ~MENU_NODISPLAY;
    ULONG  flags;
    HWND   menu;
    size_t i;
    (void)ulReserved;
    /* The object's pop-up menu, also as the title bar's pull-down; a
     * folder's open-view menu. */
    BOOL   folder = _somIsA( somSelf, _WPFolder );
    if( type != MENU_OBJECTPOPUP && type != MENU_TITLEBARPULLDOWN
        && !( type == MENU_OPENVIEWPOPUP && folder )
        && !( type >= MENU_FOLDERMENUBAR && type <= MENU_HELPPULLDOWN && folder ) ) return( NULLHANDLE );
    if( !( menu = WinCreateMenu( HWND_DESKTOP, NULL ) ) ) return( NULLHANDLE );
    if( type >= MENU_FOLDERMENUBAR && type <= MENU_HELPPULLDOWN ) {
        /* A folder's menu bar or a pull-down of it: built, not shown. */
        if( type == MENU_FOLDERMENUBAR ) WinSetWindowBits( menu, QWL_STYLE, MS_ACTIONBAR, MS_ACTIONBAR );
        if( !wrp_wps_folder_menu( menu, type ) ) { WinDestroyWindow( menu ); return( NULLHANDLE ); }
        return( menu );
    } else if( type == MENU_OPENVIEWPOPUP ) {
        flags = CTXT_OPEN | CTXT_REFRESH | CTXT_ARRANGE | CTXT_SORT | CTXT_SELECT | CTXT_FIND;
        if( _wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL ) ) flags |= CTXT_CLOSE;
        /* The session's desktop view has no Close; it has Shut down
         * (ADR-0190). */
        if( hwndOwner && WinQueryWindow( hwndOwner, QW_PARENT ) == wrp_wps_desktop_view() ) flags &= ~CTXT_CLOSE;
        open_view_items( menu, _wpFilterPopupMenu( somSelf, flags, NULLHANDLE, FALSE ) );
        if( hwndOwner && WinQueryWindow( hwndOwner, QW_PARENT ) == wrp_wps_desktop_view() ) {
            insert_item( menu, MIT_END, 0, MIS_SEPARATOR, NULLHANDLE, NULL );
            insert_item( menu, MIT_END, WRP_WPS_MENUID_SHUTDOWN, MIS_TEXT, NULLHANDLE, "S~hut down..." );
        }
    } else {
        flags = CTXT_OPEN | CTXT_SETTINGS | CTXT_HELP | CTXT_COPY | CTXT_MOVE | CTXT_LINK | CTXT_DELETE;
        if( _wpFindUseItem( somSelf, USAGE_OPENVIEW, NULL ) ) flags |= CTXT_CLOSE;
        flags = _wpFilterPopupMenu( somSelf, flags, NULLHANDLE, FALSE );
        for( i = 0; i < sizeof( std_items ) / sizeof( std_items[0] ); i++ ) {
            if( !( flags & std_items[i].ctxt ) ) continue;
            if( std_items[i].id == WPMENUID_HELP ) help_items( menu );
            else insert_item( menu, MIT_END, std_items[i].id, MIS_TEXT, NULLHANDLE, std_items[i].text );
        }
        _wpModifyPopupMenu( somSelf, menu, NULLHANDLE, (ULONG)MIT_END );
    }
    if( !( ulMenuType & MENU_NODISPLAY ) ) {
        LONG x = ptlPopupPt ? ptlPopupPt->x : 0, y = ptlPopupPt ? ptlPopupPt->y : 0;
        /* The title bar's pull-down drops from the top left (the
         * Reference: the point is ignored for it). */
        if( type == MENU_TITLEBARPULLDOWN && hwndClient ) {
            RECTL r;
            WinQueryWindowRect( hwndClient, &r );
            x = 0;
            y = r.yTop;
        }
        wrp_wps_popup( menu );
        if( !WinPopupMenu( hwndClient ? hwndClient : HWND_DESKTOP, hwndOwner, menu, x, y, 0, 0 ) ) {
            WinDestroyWindow( menu );
            return( NULLHANDLE );
        }
    }
    return( menu );
}

/* The items the object's style rules out go. */
SOM_Scope ULONG SOMLINK wpobj_wpFilterPopupMenu( WPObject *somSelf, ULONG ulFlags, HWND hwndCnr, BOOL fMultiSelect )
{
    ULONG style = _wpQueryStyle( somSelf );
    (void)hwndCnr; (void)fMultiSelect;
    if( style & OBJSTYLE_NOCOPY ) ulFlags &= ~CTXT_COPY;
    if( style & OBJSTYLE_NOMOVE ) ulFlags &= ~CTXT_MOVE;
    if( style & OBJSTYLE_NODELETE ) ulFlags &= ~CTXT_DELETE;
    if( style & OBJSTYLE_NOSETTINGS ) ulFlags &= ~CTXT_SETTINGS;
    if( style & OBJSTYLE_NOLINK ) ulFlags &= ~CTXT_LINK;
    if( style & OBJSTYLE_NOPRINT ) ulFlags &= ~CTXT_PRINT;
    return( ulFlags );
}

/* An object in the Trash Bin can be restored (ADR-0192). */
SOM_Scope BOOL SOMLINK wpobj_wpModifyPopupMenu( WPObject *somSelf, HWND hwndMenu, HWND hwndCnr, ULONG iPosition )
{
    (void)hwndCnr; (void)iPosition;
    if( wrp_wps_in_trash( somSelf ) ) {
        MENUITEM mi;
        memset( &mi, 0, sizeof( mi ) );
        mi.iPosition = 0;
        mi.afStyle = MIS_TEXT;
        mi.id = WRP_WPS_MENUID_RESTORE;
        WinSendMsg( hwndMenu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Restore" ) ) );
    }
    return( TRUE );
}

static HWND help_instance( const char *library );

/* MENUTEMPLATE as Open Watcom's wrc writes it: a block is ULONG cb, USHORT
 * codepage, USHORT reserved, USHORT count; an item is afStyle,
 * afAttribute, id, then its text (none for MIS_SEPARATOR); a MIS_SUBMENU
 * item is followed by its children's block. A count of 0 runs to the item
 * marked MIS_END (bit 15 of afStyle), as in hand-built templates. */
#define MENU_BLOCK_HEADER 10
#define MENU_BLOCK_COUNT  8
#define MENU_ITEM_FIXED   6
#define MENU_ITEM_END     0x8000
/* The deepest submenu read; deeper ones stay empty. */
#define MENU_DEPTH_MAX    8

static USHORT u16_at( const BYTE *p ) { return( (USHORT)( p[0] | p[1] << 8 ) ); }

/* Insert the items of the block at `p` (before `end`) into `menu` at `*pos`
 * (MIT_END: at the end), with their submenus; returns the block's end, or
 * NULL when the template is malformed. */
static const BYTE *insert_template_items( HWND menu, SHORT *pos, const BYTE *p, const BYTE *end, int depth )
{
    USHORT count, left;
    if( end - p < MENU_BLOCK_HEADER ) return( NULL );
    count = u16_at( p + MENU_BLOCK_COUNT );
    p += MENU_BLOCK_HEADER;
    for( left = count; count == 0 || left > 0; left-- ) {
        USHORT      style, attr, id;
        const char *text = "";
        HWND        sub = NULLHANDLE;
        BOOL        last;
        if( end - p < MENU_ITEM_FIXED ) return( NULL );
        style = u16_at( p );
        attr = u16_at( p + 2 );
        id = u16_at( p + 4 );
        p += MENU_ITEM_FIXED;
        last = count == 0 && ( style & MENU_ITEM_END );
        style &= (USHORT)~MENU_ITEM_END;
        if( !( style & MIS_SEPARATOR ) ) {
            const BYTE *nul = memchr( p, 0, (size_t)( end - p ) );
            if( !nul ) return( NULL );
            text = (const char *)p;
            p = nul + 1;
        }
        if( style & MIS_SUBMENU ) {
            SHORT at = (SHORT)MIT_END;
            if( depth + 1 < MENU_DEPTH_MAX && ( sub = WinCreateMenu( menu, NULL ) ) ) {
                if( !( p = insert_template_items( sub, &at, p, end, depth + 1 ) ) ) return( NULL );
            } else {
                return( NULL );
            }
        }
        if( insert_item_as_is( menu, *pos, id, style, sub, text ) ) {
            if( attr ) WinSendMsg( menu, MM_SETITEMATTR, MPFROM2SHORT( id, FALSE ), MPFROM2SHORT( attr, attr ) );
            if( *pos != (SHORT)MIT_END ) ( *pos )++;
        }
        if( last ) break;
    }
    return( p );
}

/* The items of menu resource MenuID of hmod, with their submenus (as
 * cascades), go into hwndMenu, or into its item SubMenuId's submenu. */
SOM_Scope BOOL SOMLINK wpobj_wpInsertPopupMenuItems( WPObject *somSelf, HWND hwndMenu, ULONG iPosition, HMODULE hmod,
                                                     ULONG MenuID, ULONG SubMenuId )
{
    HWND        into = hwndMenu;
    SHORT       pos = (SHORT)iPosition;
    PVOID       res;
    const BYTE *data;
    ULONG       size;
    BOOL        ok;
    (void)somSelf;
    if( !hwndMenu || DosGetResource( hmod, RT_MENU, MenuID, &res ) != NO_ERROR ) return( FALSE );
    if( SubMenuId ) {
        MENUITEM sub;
        if( !WinSendMsg( hwndMenu, MM_QUERYITEM, MPFROM2SHORT( SubMenuId, TRUE ), MPFROMP( &sub ) ) || !sub.hwndSubMenu ) {
            DosFreeResource( res );
            return( FALSE );
        }
        into = sub.hwndSubMenu;
    }
    data = (const BYTE *)res;
    /* The resource's size bounds what is read. */
    ok = DosQueryResourceSize( hmod, RT_MENU, MenuID, &size ) == NO_ERROR
         && insert_template_items( into, &pos, data, data + size, 0 ) != NULL;
    DosFreeResource( res );
    return( ok );
}

/* An object has no view to print here; classes that do override it. */
SOM_Scope BOOL SOMLINK wpobj_wpPrintObject( WPObject *somSelf, PPRINTDEST pPrintDest, ULONG ulReserved )
{
    (void)somSelf; (void)pPrintDest; (void)ulReserved;
    return( FALSE );
}

SOM_Scope BOOL SOMLINK wpobj_wpMenuItemSelected( WPObject *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    (void)hwndFrame;
    switch( ulMenuId ) {
    case WPMENUID_OPEN:   return( _wpViewObject( somSelf, NULLHANDLE, OPEN_DEFAULT, 0 ) != NULLHANDLE );
    case WPMENUID_PROPERTIES: return( _wpViewObject( somSelf, NULLHANDLE, OPEN_SETTINGS, 0 ) != NULLHANDLE );
    case WPMENUID_DELETE: return( wrp_wps_delete_from_menu( somSelf, hwndFrame ) );
    case WRP_WPS_MENUID_RESTORE: return( wrp_wps_restore_object( somSelf ) );
    case WPMENUID_CLOSE:  return( _wpClose( somSelf ) );
    case WPMENUID_PRINT: {
        /* On Warpine's PDF printer: no printer object to choose (round
         * nine S4). */
        PRINTDEST    pd;
        DEVOPENSTRUC dop;
        wrp_wps_default_printer( &pd, &dop );
        return( _wpPrintObject( somSelf, &pd, 0 ) );
    }
    case WPMENUID_COPY:
    case WPMENUID_MOVE:
    case WPMENUID_CREATESHADOW: return( wrp_wps_pick_folder( somSelf, ulMenuId ) != NULLHANDLE );
    case WPMENUID_HELP:
    case WPMENUID_EXTENDEDHELP: {
        ULONG panel;
        char  lib[CCHMAXPATH];
        return( _wpQueryDefaultHelp( somSelf, &panel, lib ) && _wpDisplayHelp( somSelf, panel, lib ) );
    }
    case WPMENUID_HELPINDEX: {
        ULONG panel;
        char  lib[CCHMAXPATH];
        HWND  help;
        return( _wpQueryDefaultHelp( somSelf, &panel, lib ) && ( help = help_instance( lib ) ) != NULLHANDLE
                && LONGFROMMR( WinSendMsg( help, HM_HELP_INDEX, 0, 0 ) ) == 0 );
    }
    /* The Workplace Shell's own panels on help and its keys, whatever the
     * object's own library (round five; Warpine's choice). */
    case WPMENUID_HELP_FOR_HELP:
        return( _wpDisplayHelp( somSelf, WRP_WPS_HELP_USING, (PSZ)WRP_WPS_HELP_LIBRARY ) );
    case WPMENUID_HELPKEYS:
        return( _wpDisplayHelp( somSelf, WRP_WPS_HELP_KEYS, (PSZ)WRP_WPS_HELP_LIBRARY ) );
    default:              return( FALSE );
    }
}

/* WPObject has no help for its menu items (the Reference). */
SOM_Scope BOOL SOMLINK wpobj_wpMenuItemHelpSelected( WPObject *somSelf, ULONG MenuId )
{
    (void)somSelf;
    (void)MenuId;
    return( FALSE );
}

/* ---- WPObject: help (ADR-0143) ---- */

/* The process's help instances, one per library: the "shell's" instance
 * the Reference shows help on. */
#define HELP_INSTANCES_MAX 8
static struct { char library[CCHMAXPATH]; HWND hwnd; } help_instances[HELP_INSTANCES_MAX];

/* The help instance recorded for `library`, a slot for a new one in
 * *slot (-1: none free); the caller is in the critical section. */
static HWND help_recorded( HAB hab, const char *library, int *slot )
{
    int i;
    *slot = -1;
    for( i = 0; i < HELP_INSTANCES_MAX; i++ ) {
        if( help_instances[i].hwnd && !WinIsWindow( hab, help_instances[i].hwnd ) ) help_instances[i].hwnd = NULLHANDLE;
        if( help_instances[i].hwnd && stricmp( help_instances[i].library, library ) == 0 ) return( help_instances[i].hwnd );
        if( !help_instances[i].hwnd && *slot < 0 ) *slot = i;
    }
    return( NULLHANDLE );
}

/* The help instance for `library`, made on first use; NULLHANDLE when none
 * can be made. The table is read and changed in a critical section, the
 * instance made outside it; one another thread made meanwhile wins. */
static HWND help_instance( const char *library )
{
    HAB      hab = WinQueryAnchorBlock( HWND_DESKTOP );
    HELPINIT hi;
    HWND     found, made;
    int      slot;
    if( strlen( library ) >= CCHMAXPATH ) return( NULLHANDLE );
    DosEnterCritSec();
    found = help_recorded( hab, library, &slot );
    DosExitCritSec();
    if( found ) return( found );
    if( slot < 0 ) return( NULLHANDLE );
    memset( &hi, 0, sizeof( hi ) );
    hi.cb = sizeof( hi );
    hi.pszHelpWindowTitle = TR( "Help" );
    hi.pszHelpLibraryName = (PSZ)library;
    if( !( made = WinCreateHelpInstance( hab, &hi ) ) ) return( NULLHANDLE );
    DosEnterCritSec();
    found = help_recorded( hab, library, &slot );
    if( !found && slot >= 0 ) {
        help_instances[slot].hwnd = made;
        strcpy( help_instances[slot].library, library );
    }
    DosExitCritSec();
    if( found ) { WinDestroyHelpInstance( made ); return( found ); }
    return( made );
}

SOM_Scope BOOL SOMLINK wpobj_wpDisplayHelp( WPObject *somSelf, ULONG HelpPanelId, PSZ HelpLibrary )
{
    char  lib[CCHMAXPATH];
    ULONG panel;
    HWND  help;
    if( !HelpLibrary || !*HelpLibrary ) {
        if( !_wpQueryDefaultHelp( somSelf, &panel, lib ) ) return( FALSE );
        HelpLibrary = lib;
    }
    if( !( help = help_instance( HelpLibrary ) ) ) return( FALSE );
    return( LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMLONG( HelpPanelId ), MPFROMSHORT( HM_RESOURCEID ) ) ) == 0 );
}

SOM_Scope BOOL SOMLINK wpobj_wpQueryDefaultHelp( WPObject *somSelf, PULONG pHelpPanelId, PSZ HelpLibrary )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    if( !pHelpPanelId || !HelpLibrary ) return( FALSE );
    if( !_wpclsQueryDefaultHelp( (M_WPObject *)_somGetClass( somSelf ), pHelpPanelId, HelpLibrary ) ) {
        *pHelpPanelId = 0;
        HelpLibrary[0] = '\0';
    }
    if( _helpPanel ) *pHelpPanelId = _helpPanel;
    if( _helpLibrary ) strcpy( HelpLibrary, _helpLibrary );
    return( *pHelpPanelId != 0 && HelpLibrary[0] != '\0' );
}

SOM_Scope BOOL SOMLINK wpobj_wpSetDefaultHelp( WPObject *somSelf, ULONG HelpPanelID, PSZ HelpLibrary )
{
    WPObjectData *somThis = WPObjectGetData( somSelf );
    PSZ           lib = NULL;
    if( HelpLibrary && *HelpLibrary ) {
        if( strlen( HelpLibrary ) >= CCHMAXPATH || !( lib = (PSZ)SOMMalloc( strlen( HelpLibrary ) + 1 ) ) ) return( FALSE );
        strcpy( lib, HelpLibrary );
    }
    /* HelpLibrary may be the object's own: copied before it is freed. */
    if( _helpLibrary ) SOMFree( _helpLibrary );
    _helpLibrary = lib;
    _helpPanel = HelpPanelID;
    CHANGED( somSelf );
    return( TRUE );
}

/* ---- WPObject: containers ---- */

/* The use item of the object's record in container cnr, or NULL. */
static PUSEITEM record_item( WPObject *somSelf, HWND cnr )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, u ) ) != NULL ) {
        if( ( (PRECORDITEM)( u + 1 ) )->hwndCnr == cnr ) return( u );
    }
    return( NULL );
}

/* The object's records show its current title and icon. */
static void refresh_records( WPObject *somSelf, ULONG what )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, u ) ) != NULL ) {
        PRECORDITEM r = (PRECORDITEM)( u + 1 );
        r->pRecord->pszIcon = wrp_wps_shown_title( somSelf );
        r->pRecord->hptrIcon = _wpQueryIcon( somSelf );
        fill_details( somSelf, r->pRecord, r->hwndCnr );
        WinSendMsg( r->hwndCnr, CM_INVALIDATERECORD, MPFROMP( &r->pRecord ), MPFROM2SHORT( 1, what ) );
    }
}

typedef struct { USEITEM u; RECORDITEM r; } WrpRecordUse;

SOM_Scope PMINIRECORDCORE SOMLINK wpobj_wpCnrInsertObject( WPObject *somSelf, HWND hwndCnr, PPOINTL pptlIcon,
                                                          PMINIRECORDCORE preccParent, PRECORDINSERT pRecInsert )
{
    PUSEITEM        have = record_item( somSelf, hwndCnr );
    PMINIRECORDCORE rec;
    RECORDINSERT    ri;
    WrpRecordUse   *use;
    if( !hwndCnr ) return( NULL );
    if( have ) return( ( (PRECORDITEM)( have + 1 ) )->pRecord );
    rec = (PMINIRECORDCORE)WinSendMsg( hwndCnr, CM_ALLOCRECORD, MPFROMLONG( sizeof( PVOID ) + WRP_WPS_DETAILS_MAX ),
                                       MPFROMSHORT( 1 ) );
    if( !rec ) return( NULL );
    rec->pszIcon = wrp_wps_shown_title( somSelf );
    rec->hptrIcon = _wpQueryIcon( somSelf );
    if( pptlIcon ) rec->ptlIcon = *pptlIcon;
    OBJECT_FROM_PREC( rec ) = somSelf;
    fill_details( somSelf, rec, hwndCnr );
    if( !pRecInsert ) {
        memset( &ri, 0, sizeof( ri ) );
        ri.cb = sizeof( ri );
        ri.pRecordOrder = (PRECORDCORE)CMA_END;
        ri.pRecordParent = (PRECORDCORE)preccParent;
        ri.zOrder = CMA_TOP;
        ri.cRecordsInsert = 1;
        ri.fInvalidateRecord = TRUE;
        pRecInsert = &ri;
    }
    use = (WrpRecordUse *)_wpAllocMem( somSelf, sizeof( *use ), NULL );
    if( !use || !WinSendMsg( hwndCnr, CM_INSERTRECORD, MPFROMP( rec ), MPFROMP( pRecInsert ) ) ) {
        if( use ) _wpFreeMem( somSelf, (PBYTE)use );
        WinSendMsg( hwndCnr, CM_FREERECORD, MPFROMP( &rec ), MPFROMSHORT( 1 ) );
        return( NULL );
    }
    memset( use, 0, sizeof( *use ) );
    use->u.type = USAGE_RECORD;
    use->r.hwndCnr = hwndCnr;
    use->r.pRecord = rec;
    _wpAddToObjUseList( somSelf, &use->u );
    return( rec );
}

SOM_Scope BOOL SOMLINK wpobj_wpCnrRemoveObject( WPObject *somSelf, HWND hwndCnr )
{
    PUSEITEM        u = record_item( somSelf, hwndCnr );
    PMINIRECORDCORE rec;
    if( !u ) return( FALSE );
    rec = ( (PRECORDITEM)( u + 1 ) )->pRecord;
    _wpDeleteFromObjUseList( somSelf, u );
    _wpFreeMem( somSelf, (PBYTE)u );
    if( WinIsWindow( WinQueryAnchorBlock( hwndCnr ), hwndCnr ) ) {
        WinSendMsg( hwndCnr, CM_REMOVERECORD, MPFROMP( &rec ), MPFROM2SHORT( 1, CMA_FREE | CMA_INVALIDATE ) );
    }
    return( TRUE );
}

SOM_Scope PMINIRECORDCORE SOMLINK wpobj_wpQueryCoreRecord( WPObject *somSelf )
{
    PUSEITEM u = _wpFindUseItem( somSelf, USAGE_RECORD, NULL );
    return( u ? ( (PRECORDITEM)( u + 1 ) )->pRecord : NULL );
}

/* ---- WPObject: shadows ---- */

SOM_Scope WPObject *SOMLINK wpobj_wpCreateShadowObject( WPObject *somSelf, WPFolder *Folder, BOOL fLock )
{
    return( wrp_wps_new_shadow( somSelf, (WPObject *)Folder, fLock ) );
}

/* ---- WPObject: details ---- */

/* WPObject's details data: its icon, title and class name. */
typedef struct { HPOINTER icon; PSZ title; PSZ cls; } WrpObjectDetails;

/* The most columns a details chain has (every class's together). */
#define WRP_WPS_MAX_FIELDS 256

/* The thread-local words holding each thread's WrpThreadFields (a
 * pointer's: two words in a WE program), taken at the first use. */
static void **fields_slot;

WrpThreadFields *wrp_wps_thread_fields( void )
{
    if( !fields_slot ) {
        PULONG made = NULL;
        if( DosAllocThreadLocalMemory( ( sizeof( void * ) + 3 ) / 4, &made ) != NO_ERROR || !made ) return( NULL );
        DosEnterCritSec();
        if( !fields_slot ) { fields_slot = (void **)made; made = NULL; }
        DosExitCritSec();
        if( made ) DosFreeThreadLocalMemory( made );
    }
    /* Made once a thread and kept: a thread asks again and again (each
     * view's columns, each record's details), and has no end hook. */
    if( !*fields_slot ) *fields_slot = calloc( 1, sizeof( WrpThreadFields ) );
    return( (WrpThreadFields *)*fields_slot );
}

/* The longest wait for another thread's question, and how many such waits
 * in vain a process makes: a class that always waits on another thread
 * asking too is asked for every record's data (Warpine's own). */
#define DETAILS_WAIT_MS  500
#define DETAILS_WAITS    4

static HMTX          details_mutex;
static volatile LONG details_waits;   /* waits in vain so far */

BOOL wrp_wps_lock_details( void )
{
    APIRET rc;
    if( !details_mutex ) {
        HMTX made = NULLHANDLE;
        if( DosCreateMutexSem( NULL, &made, 0, FALSE ) != NO_ERROR ) return( FALSE );
        DosEnterCritSec();
        if( !details_mutex ) { details_mutex = made; made = NULLHANDLE; }
        DosExitCritSec();
        if( made ) DosCloseMutexSem( made );
    }
    rc = DosRequestMutexSem( details_mutex, details_waits < DETAILS_WAITS ? DETAILS_WAIT_MS : SEM_IMMEDIATE_RETURN );
    /* A holder that ended while it asked leaves the mutex to this thread. */
    if( rc == NO_ERROR || rc == ERROR_SEM_OWNER_DIED ) return( TRUE );
    DosEnterCritSec();
    if( details_waits < DETAILS_WAITS ) details_waits++;
    DosExitCritSec();
    return( FALSE );
}

void wrp_wps_unlock_details( BOOL locked )
{
    if( locked ) DosReleaseMutexSem( details_mutex );
}

ULONG wrp_wps_details_size( SOMClass *cls )
{
    ULONG size = 0;
    BOOL  locked = wrp_wps_lock_details();
    _wpclsQueryDetailsInfo( (M_WPObject *)cls, NULL, &size );
    wrp_wps_unlock_details( locked );
    return( size );
}

/* `first` .. `last` (a class's own columns) appended to the chain at
 * *chain, ending it there. */
void wrp_wps_append_fields( PCLASSFIELDINFO *chain, PCLASSFIELDINFO first, PCLASSFIELDINFO last )
{
    PCLASSFIELDINFO f;
    int             n = 0;
    last->pNextFieldInfo = NULL;
    if( !chain ) return;
    if( !*chain ) { *chain = first; return; }
    /* Bounded: a chain linked into itself ends the walk (ADR-0191). */
    for( f = *chain; f->pNextFieldInfo && n < WRP_WPS_MAX_FIELDS; f = f->pNextFieldInfo ) n++;
    if( f->pNextFieldInfo ) return;
    f->pNextFieldInfo = first;
}

static void field( PCLASSFIELDINFO f, ULONG flData, ULONG flTitle, PSZ title, ULONG off, ULONG len, PCLASSFIELDINFO next )
{
    memset( f, 0, sizeof( *f ) );
    f->cb = sizeof( *f );
    f->flData = flData | CFA_HORZSEPARATOR | CFA_SEPARATOR;
    f->flTitle = flTitle;
    f->pTitleData = title;
    f->offFieldData = off;
    f->ulLenFieldData = len;
    f->pNextFieldInfo = next;
}

SOM_Scope ULONG SOMLINK wpobjM_wpclsQueryDetailsInfo( M_WPObject *somSelf, PCLASSFIELDINFO *ppClassFieldInfo, PULONG pSize )
{
    /* This thread's copy, linked anew (round nine S2; ADR-0191 rule 8:
     * one shared chain was rewritten by two threads under each other). */
    WrpThreadFields *t = wrp_wps_thread_fields();
    PCLASSFIELDINFO  object_fields = t ? t->object : NULL;
    (void)somSelf;
    if( !object_fields ) return( 0 );
    field( &object_fields[0], CFA_BITMAPORICON | CFA_CENTER, CFA_CENTER, "Icon", offsetof( WrpObjectDetails, icon ), sizeof( HPOINTER ),
           &object_fields[1] );
    field( &object_fields[1], CFA_STRING, CFA_LEFT, "Title", offsetof( WrpObjectDetails, title ), sizeof( PSZ ),
           &object_fields[2] );
    field( &object_fields[2], CFA_STRING, CFA_LEFT, "Class", offsetof( WrpObjectDetails, cls ), sizeof( PSZ ), NULL );
    wrp_wps_append_fields( ppClassFieldInfo, &object_fields[0], &object_fields[2] );
    if( pSize ) *pSize += sizeof( WrpObjectDetails );
    return( 3 );
}

SOM_Scope BOOL SOMLINK wpobj_wpQueryDetailsData( WPObject *somSelf, PVOID *ppDetailsData, PULONG pcp )
{
    if( ppDetailsData && *ppDetailsData ) {
        WrpObjectDetails d;
        d.icon = _wpQueryIcon( somSelf );
        d.title = _wpQueryTitle( somSelf );
        d.cls = _somGetClassName( somSelf );
        memcpy( *ppDetailsData, &d, sizeof( d ) );
        *ppDetailsData = (PBYTE)*ppDetailsData + sizeof( d );
    }
    if( pcp ) *pcp += sizeof( WrpObjectDetails );
    return( TRUE );
}

/* The object's details data in record `rec` (after the object), when its
 * class's data fits. In a folder's details view of a class the object is
 * not of (wpSetFldrDetailsClass) only WPObject's part is kept: the rest
 * is another class's, which the view's columns would misread. */
static void fill_details( WPObject *obj, PMINIRECORDCORE rec, HWND cnr )
{
    PBYTE     base = (PBYTE)rec + WRP_WPS_DETAILS_OFFSET;
    ULONG     size = wrp_wps_details_size( _somGetClass( obj ) ), cb = 0, own;
    PVOID     at = base;
    SOMClass *shown = wrp_wps_details_class_of( cnr );
    memset( base, 0, WRP_WPS_DETAILS_MAX );
    if( size > WRP_WPS_DETAILS_MAX ) return;
    _wpQueryDetailsData( obj, &at, &cb );
    /* The Title column as the icon's text is (the object's part is first). */
    if( cb >= sizeof( WrpObjectDetails ) ) ( (WrpObjectDetails *)base )->title = wrp_wps_shown_title( obj );
    if( shown && !_somIsA( obj, shown ) ) {
        own = wrp_wps_details_size( (SOMClass *)_WPObject );
        if( own < WRP_WPS_DETAILS_MAX ) memset( base + own, 0, WRP_WPS_DETAILS_MAX - own );
    }
}

SOM_Scope void SOMLINK wpobj_wpCnrRefreshDetails( WPObject *somSelf )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_RECORD, u ) ) != NULL ) {
        PRECORDITEM r = (PRECORDITEM)( u + 1 );
        fill_details( somSelf, r->pRecord, r->hwndCnr );
        WinSendMsg( r->hwndCnr, CM_INVALIDATERECORD, MPFROMP( &r->pRecord ), MPFROM2SHORT( 1, CMA_TEXTCHANGED ) );
    }
    wrp_wps_refilter( somSelf );
}

/* The class name: a subclass appends its own part. */
SOM_Scope BOOL SOMLINK wpobj_wpIdentify( WPObject *somSelf, PSZ pszIdentity )
{
    const char *cls = _somGetClassName( somSelf );
    size_t      n = cls ? strlen( cls ) : 0;
    if( !pszIdentity || !n || n >= CCHMAXSTRING ) return( FALSE );
    memcpy( pszIdentity, cls, n + 1 );
    return( TRUE );
}

/* ICONPOS's place, when the object's setup gave one (percent of the view). */
BOOL wrp_wps_initial_icon_pos( WPObject *obj, PLONG px, PLONG py )
{
    WPObjectData *somThis = WPObjectGetData( obj );
    if( !_iconPosSet ) return( FALSE );
    *px = _iconPosX;
    *py = _iconPosY;
    return( TRUE );
}

/* ---- WPObject: settings (ADR-0144, wpsettings.c) ---- */

/* General, then Window: each goes in first, so Window is on top. */
SOM_Scope BOOL SOMLINK wpobj_wpAddSettingsPages( WPObject *somSelf, HWND hwndNotebook )
{
    BOOL ok = _wpAddObjectGeneralPage( somSelf, hwndNotebook ) != 0;
    return( _wpAddObjectWindowPage( somSelf, hwndNotebook ) != 0 && ok );
}

SOM_Scope ULONG SOMLINK wpobj_wpInsertSettingsPage( WPObject *somSelf, HWND hwndNotebook, PPAGEINFO ppageinfo )
{
    return( wrp_wps_insert_page( somSelf, hwndNotebook, ppageinfo ) );
}

SOM_Scope ULONG SOMLINK wpobj_wpAddObjectGeneralPage( WPObject *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_GENERAL ) );
}

SOM_Scope ULONG SOMLINK wpobj_wpAddObjectWindowPage( WPObject *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_WINDOW ) );
}

SOM_Scope ULONG SOMLINK wpobj_wpQueryButtonAppearance( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->buttonAppearance );
}

/* An unknown value is ignored. */
SOM_Scope void SOMLINK wpobj_wpSetButtonAppearance( WPObject *somSelf, ULONG ulButtonType )
{
    if( ulButtonType != DEFAULTBUTTON && ulButtonType != HIDEBUTTON && ulButtonType != MINBUTTON ) return;
    WPObjectGetData( somSelf )->buttonAppearance = ulButtonType;
    CHANGED( somSelf );
}

SOM_Scope ULONG SOMLINK wpobj_wpQueryMinWindow( WPObject *somSelf )
{
    return( WPObjectGetData( somSelf )->minWindow );
}

SOM_Scope void SOMLINK wpobj_wpSetMinWindow( WPObject *somSelf, ULONG ulMinWindow )
{
    if( ulMinWindow > MINWIN_DESKTOP ) return;
    WPObjectGetData( somSelf )->minWindow = ulMinWindow;
    CHANGED( somSelf );
}

SOM_Scope BOOL SOMLINK wpobjM_wpclsQuerySettingsPageSize( M_WPObject *somSelf, PSIZEL pSizl )
{
    M_WPObjectData *somThis = M_WPObjectGetData( somSelf );
    if( !pSizl ) return( FALSE );
    pSizl->cx = _pageCx > 0 ? _pageCx : SETTINGS_PAGE_CX;
    pSizl->cy = _pageCy > 0 ? _pageCy : SETTINGS_PAGE_CY;
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpobjM_wpclsSetSettingsPageSize( M_WPObject *somSelf, PSIZEL pSizel )
{
    M_WPObjectData *somThis = M_WPObjectGetData( somSelf );
    if( !pSizel || pSizel->cx <= 0 || pSizel->cy <= 0 ) return( FALSE );
    _pageCx = pSizel->cx;
    _pageCy = pSizel->cy;
    return( TRUE );
}

/* The system's button appearance (Warpine's choice: minimize buttons). */
SOM_Scope ULONG SOMLINK wpobjM_wpclsQueryButtonAppearance( M_WPObject *somSelf )
{
    (void)somSelf;
    return( MINBUTTON );
}
