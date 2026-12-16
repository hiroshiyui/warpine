/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpabstract.c - WPAbstract and M_WPAbstract (ADR-0129): Workplace
 * objects kept in the user profile, in Warpine's own record format
 * (wpsint.h). The code is Warpine's own.
 *
 * An object WinCreateObject recorded (no saved values yet) is made when a
 * process first asks for it: titled by its class, then wpSetupOnce with
 * what was queued (ADR-0130); a stored object gets what WinSetObjectData
 * queued through wpSetup, when it is awakened or asked for again.
 */
#define INCL_WINWORKPLACE
#define INCL_WINSHELLDATA
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "wpabstract.ih"
#include <wpfolder.h>
#include "wpsint.h"


static void handle_key( HOBJECT h, char key[9] )
{
    sprintf( key, "%08lX", (unsigned long)h );
}

static BOOL stored( HOBJECT h )
{
    char  key[9];
    ULONG cb = 0;
    handle_key( h, key );
    return( PrfQueryProfileSize( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, key, &cb ) && cb > 0 );
}

/* The handle an object ID names in the user profile; NULLHANDLE when it
 * names none that is still stored. */
static HOBJECT id_handle( PSZ id )
{
    HOBJECT h = NULLHANDLE;
    ULONG   cb = sizeof( h );
    if( !id || !PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_IDS, id, &h, &cb ) || cb != sizeof( h ) ) return( NULLHANDLE );
    return( stored( h ) ? h : NULLHANDLE );
}

/* A handle no stored object has, for an object of class `cls`: given out
 * with its record under the user profile's lock (WrpWpsReserveHandle,
 * ADR-0130 addendum), so no other process or thread gives it out too. */
static HOBJECT new_handle( SOMObject *obj )
{
    ULONG h = NULLHANDLE;
    if( WrpWpsReserveHandle( (PCSZ)_somGetClassName( obj ), &h ) != NO_ERROR ) return( NULLHANDLE );
    return( (HOBJECT)h );
}

static char *copy_string( const char *s )
{
    size_t n = strlen( s ) + 1;
    char  *p = (char *)SOMMalloc( n );
    if( p ) memcpy( p, s, n );
    return( p );
}

/* ---- WPAbstract ---- */

SOM_Scope void SOMLINK wpab_wpUnInitData( WPAbstract *somSelf )
{
    WPAbstractData *somThis = WPAbstractGetData( somSelf );
    if( _storedID ) SOMFree( _storedID );
    _storedID = 0;
    WPAbstract_parent_WPObject_wpUnInitData( somSelf );
}

/* The object's record written: its class, then its saved values (after
 * wpSaveState), under its handle (given now when it has none); its
 * object ID mapped to the handle. */
SOM_Scope BOOL SOMLINK wpab_wpSaveImmediate( WPAbstract *somSelf )
{
    WPAbstractData *somThis = WPAbstractGetData( somSelf );
    PSZ             id;
    ULONG           size;
    unsigned char  *rec;
    char            key[9];
    BOOL            ok;
    if( !WPAbstract_parent_WPObject_wpSaveImmediate( somSelf ) ) return( FALSE );
    if( !_handle ) {
        HOBJECT h = new_handle( somSelf );
        if( !h || !wrp_wps_register( h, somSelf, TRUE ) ) return( FALSE );
        _handle = h;
    }
    if( !( rec = wrp_wps_record_make( somSelf, &size ) ) ) return( FALSE );
    handle_key( _handle, key );
    ok = PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, key, rec, size );
    SOMFree( rec );
    if( !ok ) return( FALSE );
    /* The object ID: an old one let go, the current one mapped. */
    id = _wpQueryObjectID( somSelf );
    if( _storedID && ( !id || strcmp( id, _storedID ) != 0 ) ) {
        if( id_handle( _storedID ) == _handle ) PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_IDS, _storedID, 0, 0 );
        SOMFree( _storedID );
        _storedID = 0;
    }
    if( id && !_storedID ) {
        if( !PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_IDS, id, &_handle, sizeof( _handle ) ) ) return( FALSE );
        _storedID = copy_string( id );
    }
    return( TRUE );
}

/* The persistent form goes first (the Reference), then the object. */
SOM_Scope BOOL SOMLINK wpab_wpFree( WPAbstract *somSelf )
{
    WPAbstractData *somThis = WPAbstractGetData( somSelf );
    /* Before its record goes: other threads' locks waited for first. */
    if( !wrp_wps_free_begin( (WPObject *)somSelf ) ) return( FALSE );
    if( _handle ) {
        char key[9];
        handle_key( _handle, key );
        PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, key, 0, 0 );
        PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_LOCATIONS, key, 0, 0 );
        if( _storedID && id_handle( _storedID ) == NULLHANDLE )
            PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_IDS, _storedID, 0, 0 );
    }
    return( WPAbstract_parent_WPObject_wpFree( somSelf ) );
}

SOM_Scope HOBJECT SOMLINK wpab_wpQueryHandle( WPAbstract *somSelf )
{
    return( WPAbstractGetData( somSelf )->handle );
}

/* As WPObject's, its handle in the container name too (round eight S8):
 * a view in another process, which cannot use the object's pointer,
 * awakens it from the user profile by that handle (wrp_wps_drag_object),
 * so it is saved first. */
SOM_Scope BOOL SOMLINK wpab_wpFormatDragItem( WPAbstract *somSelf, PDRAGITEM pdrgItem )
{
    char   name[WRP_WPS_DRAG_HANDLE_LEN];
    HOBJECT h = _wpQueryHandle( somSelf );
    if( !WPAbstract_parent_WPObject_wpFormatDragItem( somSelf, pdrgItem ) ) return( FALSE );
    if( h ) {
        _wpSaveImmediate( somSelf );
        snprintf( name, sizeof( name ), WRP_WPS_DRAG_HANDLE "%08lX", (unsigned long)h );
        pdrgItem->hstrContainerName = DrgAddStrHandle( name );
    }
    return( TRUE );
}

/* The class name, then the handle in hexadecimal (Warpine's own part). */
SOM_Scope BOOL SOMLINK wpab_wpIdentify( WPAbstract *somSelf, PSZ pszIdentity )
{
    size_t n;
    if( !WPAbstract_parent_WPObject_wpIdentify( somSelf, pszIdentity ) ) return( FALSE );
    n = strlen( pszIdentity );
    if( n + 9 > CCHMAXSTRING ) return( FALSE );
    sprintf( pszIdentity + n, "%08lX", (unsigned long)_wpQueryHandle( somSelf ) );
    return( TRUE );
}

/* An object ID names one object: one another stored object has is
 * refused. */
SOM_Scope BOOL SOMLINK wpab_wpSetObjectID( WPAbstract *somSelf, PSZ pszObjectID )
{
    HOBJECT other = id_handle( pszObjectID );
    if( other && other != WPAbstractGetData( somSelf )->handle ) return( FALSE );
    return( WPAbstract_parent_WPObject_wpSetObjectID( somSelf, pszObjectID ) );
}

/* Moved: its new folder recorded. */
SOM_Scope BOOL SOMLINK wpab_wpMoveObject( WPAbstract *somSelf, WPFolder *Folder )
{
    if( !WPAbstract_parent_WPObject_wpMoveObject( somSelf, Folder ) ) return( FALSE );
    wrp_wps_set_location( (WPObject *)somSelf, Folder );
    return( TRUE );
}

/* ---- Folders (ADR-0130 addendum 2026-12-05) ---- */

void wrp_wps_set_location( WPObject *obj, WPFolder *folder )
{
    HOBJECT h, f;
    char    key[9];
    if( !_somIsA( obj, _WPAbstract ) || !( h = WPAbstractGetData( obj )->handle ) ) return;
    handle_key( h, key );
    f = folder ? _wpQueryHandle( folder ) : NULLHANDLE;
    PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_LOCATIONS, key, f ? &f : 0, f ? sizeof( f ) : 0 );
}

void wrp_wps_add_located( WPFolder *folder )
{
    HOBJECT f = _wpQueryHandle( folder );
    ULONG   size = 0;
    char   *keys, *k;
    if( !f || !PrfQueryProfileSize( HINI_USERPROFILE, WRP_WPS_APP_LOCATIONS, 0, &size ) || size == 0
        || size > WRP_WPS_MAX_RECORD )
        return;
    if( !( keys = (char *)SOMMalloc( size + 2 ) ) ) return;
    if( PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_LOCATIONS, 0, keys, &size ) ) {
        /* Two NULs: a list cut short (it grew meanwhile) still ends. */
        keys[size] = keys[size + 1] = '\0';
        /* The key list: names, each NUL-terminated, ended by an empty one. */
        for( k = keys; *k; k += strlen( k ) + 1 ) {
            HOBJECT   in = NULLHANDLE, h;
            ULONG     cb = sizeof( in );
            WPObject *obj;
            char     *end;
            if( !PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_LOCATIONS, k, &in, &cb ) || cb != sizeof( in ) || in != f )
                continue;
            h = (HOBJECT)strtoul( k, &end, 16 );
            if( *end || !( obj = _wpclsQueryObject( _WPObject, h ) ) ) continue;
            /* Out of the folder it was listed in before, its folder set and
             * listed here, in one critical section, nothing asked of the
             * object (another thread's wpFree may have freed it since the
             * look-up): one added stays locked while it is listed, one
             * already listed gives back the lock just taken. */
            wrp_wps_move_content( folder, obj, TRUE );
        }
    }
    SOMFree( keys );
}

/* ---- M_WPAbstract ---- */

/* A new object is stored at once, with its folder. */
SOM_Scope WPObject *SOMLINK wpabM_wpclsNew( M_WPAbstract *somSelf, PSZ pszTitle, PSZ pszSetupEnv,
                                            WPFolder *Folder, BOOL fLock )
{
    WPObject *obj = M_WPAbstract_parent_M_WPObject_wpclsNew( somSelf, pszTitle, pszSetupEnv, Folder, fLock );
    if( obj && !_wpSaveImmediate( obj ) ) {
        _wpFree( obj );
        return( 0 );
    }
    if( obj && Folder ) wrp_wps_set_location( obj, Folder );
    return( obj );
}

/* ---- Awakening ---- */

/* The setup string queued for handle h, taken from the user profile
 * (SOMMalloc'd, NUL-terminated); NULL when nothing is queued. */
static char *take_pending( HOBJECT h )
{
    char  key[9], *text;
    ULONG size = 0;
    handle_key( h, key );
    if( !PrfQueryProfileSize( HINI_USERPROFILE, WRP_WPS_APP_PENDING, key, &size ) || size == 0
        || size > WRP_WPS_MAX_RECORD )
        return( 0 );
    if( !( text = (char *)SOMMalloc( size + 1 ) ) ) return( 0 );
    if( !PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_PENDING, key, text, &size ) ) { SOMFree( text ); return( 0 ); }
    text[size] = '\0';
    PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_APP_PENDING, key, 0, 0 );
    return( text );
}

void wrp_wps_apply_pending( WPObject *obj )
{
    HOBJECT h;
    char   *pending;
    if( !_somIsA( obj, _WPAbstract ) || !( h = WPAbstractGetData( obj )->handle ) ) return;
    if( !( pending = take_pending( h ) ) ) return;
    _wpSetup( obj, pending );
    SOMFree( pending );
    _wpSaveImmediate( obj );
}

SOMClass *wrp_wps_find_class( const char *name )
{
    char      module[CCHMAXPATH], replaced[2][WP_MAX_TITLE];
    somId     id;
    SOMClass *cls;
    int       hops;
    if( !name || !*name ) return( 0 );
    /* WinReplaceObjectClass: the class that replaces it, followed a few
     * steps (a cycle of replacements ends there); each step into the
     * buffer the name is not in. */
    for( hops = 0; hops < 4; hops++ ) {
        char *into = replaced[hops & 1];
        if( PrfQueryProfileString( HINI_USERPROFILE, WRP_WPS_APP_REPLACEMENTS, (PSZ)name, 0, into, WP_MAX_TITLE ) <= 1 )
            break;
        name = into;
    }
    id = somIdFromString( (char *)name );
    cls = _somFindClass( SOMClassMgrObject, id, 0, 0 );
    if( !cls && PrfQueryProfileString( HINI_USERPROFILE, WRP_WPS_APP_CLASSES, (PSZ)name, 0, module, sizeof( module ) ) > 1 )
        cls = _somFindClsInFile( SOMClassMgrObject, id, 0, 0, module );
    return( cls );
}

WPObject *wrp_wps_awaken( HOBJECT h )
{
    char           key[9], name[WP_MAX_TITLE], *pending = 0;
    ULONG          size = 0, count = 0, part_len;
    const unsigned char *part;
    unsigned char *rec;
    SOMClass      *cls;
    WPObject      *obj = 0;
    BOOL           fresh;
    handle_key( h, key );
    if( !PrfQueryProfileSize( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, key, &size ) || size < 12 || size > WRP_WPS_MAX_RECORD )
        return( 0 );
    if( !( rec = (unsigned char *)SOMMalloc( size ) ) ) return( 0 );
    if( !PrfQueryProfileData( HINI_USERPROFILE, WRP_WPS_APP_OBJECTS, key, rec, &size )
        || !wrp_wps_record_parse( rec, size, name, &part, &part_len ) )
        goto done;
    /* Only a class the process has, or can load from its registered DLL,
     * that stores its objects here. */
    cls = wrp_wps_find_class( name );
    if( !cls || !_somDescendedFrom( cls, _WPAbstract ) ) goto done;
    /* No saved values: WinCreateObject's, not made by any process yet. */
    if( part_len >= 4 ) memcpy( &count, part, 4 );
    fresh = ( count == 0 );
    if( !( obj = (WPObject *)_somNew( cls ) ) ) goto done;
    WPAbstractGetData( obj )->handle = h;
    /* Listed not ready: another thread asking for the handle waits until
     * its state is restored (wrp_wps_mark_ready below). */
    if( !wrp_wps_register( h, obj, FALSE ) || !wrp_wps_store_read( obj, part, part_len ) ) {
        WPAbstractGetData( obj )->handle = NULLHANDLE;
        _somFree( obj );
        obj = 0;
        goto done;
    }
    pending = take_pending( h );
    if( fresh ) {
        /* Made now, as wpclsNew makes an object; when its setup fails the
         * creation ends and the record goes (wpFree). */
        PSZ title = _wpclsQueryTitle( (M_WPObject *)cls );
        if( ( title && !_wpSetTitle( obj, title ) ) || !_wpSetupOnce( obj, pending ? pending : (PSZ)"" ) ) {
            _wpFree( obj );
            obj = 0;
            goto done;
        }
    } else if( !_wpRestoreState( obj, 0 ) || ( pending && !_wpSetup( obj, pending ) ) ) {
        WPAbstractGetData( obj )->handle = NULLHANDLE;
        _somFree( obj );
        obj = 0;
        goto done;
    }
    WPAbstractGetData( (WPAbstract *)obj )->storedID = _wpQueryObjectID( obj ) ? copy_string( _wpQueryObjectID( obj ) ) : 0;
    wrp_wps_set_initialized( obj );
    wrp_wps_mark_ready( obj );
    if( fresh || pending ) _wpSaveImmediate( obj );
done:
    if( pending ) SOMFree( pending );
    SOMFree( rec );
    return( obj );
}
