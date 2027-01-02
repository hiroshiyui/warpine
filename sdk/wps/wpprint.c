/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpprint.c - WPPrinter: the printer object, for Warpine's PDF printer.
 *
 * The code is Warpine's own, from the Presentation Manager Reference's
 * DM_PRINTOBJECT and the Workplace Shell Programming Reference's
 * description of the class.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stdlib.h>
#include <string.h>
#include "wpprint.ih"
#include <wpfolder.h>
#include "wpsint.h"

/* Where the PDF printer's files go (ADR-0202). */
#define SPOOL_FOLDER "C:\\SPOOL"

/* Opened, the printer shows its finished jobs. */
SOM_Scope HWND SOMLINK wppr_wpOpen( WPPrinter *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    WPObject *jobs;
    HWND      view;
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_CONTENTS ) return( WPPrinter_parent_WPAbstract_wpOpen( somSelf, hwndCnr, ulView, param ) );
    DosCreateDir( SPOOL_FOLDER, NULL );
    if( !( jobs = _wpclsQueryObjectFromPath( _WPFileSystem, SPOOL_FOLDER ) ) ) return( NULLHANDLE );
    view = _wpViewObject( jobs, NULLHANDLE, OPEN_CONTENTS, 0 );
    _wpUnlockObject( jobs );
    return( view );
}

/* Whether `obj` can be printed: its menu then has a Print item. */
static BOOL printable( WPObject *obj )
{
    return( ( _wpFilterPopupMenu( obj, 0, NULLHANDLE, FALSE ) & CTXT_PRINT ) != 0 );
}

/* What prints itself, or can be printed, may be dropped: always a copy. */
SOM_Scope MRESULT SOMLINK wppr_wpDragOver( WPPrinter *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    USHORT i, n;
    (void)somSelf; (void)hwndCnr;
    if( !pdrgInfo || !( n = (USHORT)DrgQueryDragitemCount( pdrgInfo ) ) ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    for( i = 0; i < n; i++ ) {
        PDRAGITEM it = DrgQueryDragitemPtr( pdrgInfo, i );
        BOOL      awoken, ok;
        WPObject *obj;
        if( wrp_wps_prints_itself( it ) ) continue;
        obj = wrp_wps_drag_object( pdrgInfo, it, &awoken );
        ok = obj && printable( obj );
        if( obj && awoken ) _wpUnlockObject( obj );
        if( !ok ) return( MRFROM2SHORT( DOR_NODROP, DO_COPY ) );
    }
    return( MRFROM2SHORT( DOR_DROP, DO_COPY ) );
}

/* The printer's description, in memory below 4 GB (the SOM heap's) with
 * the array it points to: it is given to the source. */
typedef struct {
    PRINTDEST    dest;
    DEVOPENSTRUC open;
    char         queue[sizeof( WRP_WPS_PDF_QUEUE )];
    char         token[2];
} DESCRIPTION;

static DESCRIPTION *describe_printer( void )
{
    DESCRIPTION *d = (DESCRIPTION *)SOMMalloc( sizeof( *d ) );
    if( !d ) return( NULL );
    wrp_wps_default_printer( &d->dest, &d->open );
    strcpy( d->queue, WRP_WPS_PDF_QUEUE );
    strcpy( d->token, "*" );
    d->open.pszLogAddress = d->open.pszDriverName = d->dest.pszPrinter = d->queue;
    d->dest.pszToken = d->token;
    return( d );
}

SOM_Scope MRESULT SOMLINK wppr_wpDrop( WPPrinter *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    DESCRIPTION *d;
    WPObject    *obj;
    BOOL         awoken, ok = FALSE;
    ULONG        who;
    (void)somSelf; (void)hwndCnr;
    if( !pdrgInfo || !pdrgItem || !( d = describe_printer() ) ) return( (MRESULT)RC_DROP_ERROR );
    who = wrp_wps_ask_to_print( pdrgInfo, pdrgItem, &d->dest );
    if( who == DRR_TARGET && ( obj = wrp_wps_drag_object( pdrgInfo, pdrgItem, &awoken ) ) != NULL ) {
        ok = printable( obj ) && _wpPrintObject( obj, &d->dest, 0 );
        if( awoken ) _wpUnlockObject( obj );
    }
    SOMFree( d );
    return( (MRESULT)( who == DRR_SOURCE || ok ? RC_DROP_ITEMCOMPLETE : RC_DROP_ERROR ) );
}

SOM_Scope HPOINTER SOMLINK wpprM_wpclsQueryIcon( M_WPPrinter *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "printer", SPTR_FILE ) );
}

SOM_Scope PSZ SOMLINK wpprM_wpclsQueryTitle( M_WPPrinter *somSelf )
{
    (void)somSelf;
    return( WRP_WPS_PRINTER_TITLE );
}

SOM_Scope ULONG SOMLINK wpprM_wpclsQueryDefaultView( M_WPPrinter *somSelf )
{
    (void)somSelf;
    return( OPEN_CONTENTS );
}
