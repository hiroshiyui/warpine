/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpshadow.c - WPShadow (ADR-0129 addendum): a persistent link to another
 * object, kept in the user profile by WPAbstract. The code is Warpine's
 * own, from the Workplace Shell Programming Reference's descriptions.
 *
 * - The link is the object's persistent handle (a stored object's, or a
 *   file's: WinQueryObject), saved with the shadow; the object is found
 *   (and awakened) through wpclsQueryObject when it is needed, so a shadow
 *   never holds a pointer to an object that may be gone.
 * - Opening, the menu's actions (Delete deletes the shadow) and the icon
 *   are the linked object's; wpSetTitle renames the linked object,
 *   wpSetShadowTitle the shadow only. A shadow of a shadow links to the
 *   original. Setup key SHADOWID: an object ID or a fully qualified name.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include "wpshadow.ih"
#include "wpfolder.h"
#include "wpsint.h"

#define SHD_CLASS    "WPShadow"
#define SHD_KEY_LINK 1
/* The longest SHADOWID value. */
#define SHD_VALUE_MAX 260

/* A new shadow of `of` in `folder` (wpCreateShadowObject). */
WPObject *wrp_wps_new_shadow( WPObject *of, WPObject *folder, BOOL fLock )
{
    WPObject *sh;
    if( ( _wpQueryStyle( of ) & OBJSTYLE_NOLINK ) || !_wpQueryHandle( of ) ) return( 0 );
    WPShadowNewClass( WPShadow_MajorVersion, WPShadow_MinorVersion );
    sh = _wpclsNew( _WPShadow, _wpQueryTitle( of ), "", (WPFolder *)folder, FALSE );
    if( !sh ) return( 0 );
    if( !_wpSetLinkToObject( (WPShadow *)sh, of ) ) { _wpFree( sh ); return( 0 ); }
    if( folder ) _wpAddToContent( (WPFolder *)folder, sh );
    if( fLock ) _wpLockObject( sh );
    return( sh );
}

/* The most shadows followed to an object: a shadow is made of the object
 * itself, so only a changed or damaged profile has one of a shadow, or a
 * circle of them. */
#define SHD_DEPTH_MAX 16

/* The object, never another shadow: whoever asks goes by what it is. */
SOM_Scope WPObject *SOMLINK wpsh_wpQueryShadowedObject( WPShadow *somSelf, BOOL fLock )
{
    HOBJECT   link = WPShadowGetData( somSelf )->link;
    WPObject *obj;
    int       depth;
    for( depth = 0; depth < SHD_DEPTH_MAX; depth++ ) {
        if( !link || !( obj = _wpclsQueryObject( _WPObject, link ) ) ) return( 0 );
        if( !_somIsA( obj, _WPShadow ) ) {
            if( !fLock ) _wpUnlockObject( obj );
            return( obj );
        }
        link = WPShadowGetData( obj )->link;
        _wpUnlockObject( obj );
    }
    return( 0 );
}

SOM_Scope BOOL SOMLINK wpsh_wpSetLinkToObject( WPShadow *somSelf, WPObject *FromObject )
{
    HOBJECT h;
    /* A shadow of a shadow is a shadow of the original. */
    if( FromObject && _somIsA( FromObject, _WPShadow ) ) {
        FromObject = _wpQueryShadowedObject( (WPShadow *)FromObject, FALSE );
    }
    if( !FromObject || FromObject == (WPObject *)somSelf || !( h = _wpQueryHandle( FromObject ) ) ) return( FALSE );
    WPShadowGetData( somSelf )->link = h;
    return( _wpSaveDeferred( somSelf ) );
}

SOM_Scope BOOL SOMLINK wpsh_wpSetShadowTitle( WPShadow *somSelf, PSZ pszNewTitle )
{
    return( WPShadow_parent_WPAbstract_wpSetTitle( somSelf, pszNewTitle ) );
}

/* The linked object's title changes with the shadow's (once the shadow is
 * made: not while it is set up or restored). */
SOM_Scope BOOL SOMLINK wpsh_wpSetTitle( WPShadow *somSelf, PSZ pszNewTitle )
{
    WPObject *obj = _wpIsObjectInitialized( somSelf ) ? _wpQueryShadowedObject( somSelf, TRUE ) : 0;
    BOOL      ok = TRUE;
    if( obj ) {
        ok = _wpSetTitle( obj, pszNewTitle );
        _wpUnlockObject( obj );
    }
    return( ok && WPShadow_parent_WPAbstract_wpSetTitle( somSelf, pszNewTitle ) );
}

SOM_Scope BOOL SOMLINK wpsh_wpSetup( WPShadow *somSelf, PSZ pszSetupString )
{
    char  v[SHD_VALUE_MAX];
    ULONG cb = sizeof( v );
    if( !WPShadow_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( _wpScanSetupString( somSelf, pszSetupString, "SHADOWID", v, &cb ) ) {
        WPObject *obj = _wpclsQueryObject( _WPObject, WinQueryObject( v ) );
        BOOL      ok;
        if( !obj ) return( FALSE );
        ok = _wpSetLinkToObject( somSelf, obj );
        /* Without a TITLE of its own, the shadow shows the object's. */
        cb = 0;
        if( ok && !_wpScanSetupString( somSelf, pszSetupString, "TITLE", NULL, &cb ) ) {
            WPShadow_parent_WPAbstract_wpSetTitle( somSelf, _wpQueryTitle( obj ) );
        }
        _wpUnlockObject( obj );
        return( ok );
    }
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpsh_wpSaveState( WPShadow *somSelf )
{
    return( WPShadow_parent_WPAbstract_wpSaveState( somSelf )
            && _wpSaveLong( somSelf, SHD_CLASS, SHD_KEY_LINK, WPShadowGetData( somSelf )->link ) );
}

SOM_Scope BOOL SOMLINK wpsh_wpRestoreState( WPShadow *somSelf, ULONG ulReserved )
{
    ULONG link;
    if( !WPShadow_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreLong( somSelf, SHD_CLASS, SHD_KEY_LINK, &link ) ) WPShadowGetData( somSelf )->link = link;
    return( TRUE );
}

SOM_Scope HPOINTER SOMLINK wpsh_wpQueryIcon( WPShadow *somSelf )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpQueryIcon( obj ) : WPShadow_parent_WPAbstract_wpQueryIcon( somSelf ) );
}

SOM_Scope HWND SOMLINK wpsh_wpOpen( WPShadow *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpOpen( obj, hwndCnr, ulView, param ) : NULLHANDLE );
}

SOM_Scope HWND SOMLINK wpsh_wpViewObject( WPShadow *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpViewObject( obj, hwndCnr, ulView, param ) : NULLHANDLE );
}

/* Delete deletes the shadow; the other actions are the object's. */
SOM_Scope BOOL SOMLINK wpsh_wpMenuItemSelected( WPShadow *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    WPObject *obj;
    if( ulMenuId == WPMENUID_DELETE ) return( WPShadow_parent_WPAbstract_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
    obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpMenuItemSelected( obj, hwndFrame, ulMenuId ) : FALSE );
}

/* What is dragged over or dropped on a shadow goes to its object. */
SOM_Scope MRESULT SOMLINK wpsh_wpDragOver( WPShadow *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpDragOver( obj, hwndCnr, pdrgInfo ) : MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
}

SOM_Scope MRESULT SOMLINK wpsh_wpDrop( WPShadow *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpDrop( obj, hwndCnr, pdrgInfo, pdrgItem ) : (MRESULT)RC_DROP_ERROR );
}

/* A shadow of a shadow is one of the original. */
SOM_Scope WPObject *SOMLINK wpsh_wpCreateShadowObject( WPShadow *somSelf, WPFolder *Folder, BOOL fLock )
{
    WPObject *obj = _wpQueryShadowedObject( somSelf, FALSE );
    return( obj ? _wpCreateShadowObject( obj, Folder, fLock ) : 0 );
}
