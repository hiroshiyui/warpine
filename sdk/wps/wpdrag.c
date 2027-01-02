/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdrag.c - what the Workplace objects ask of the source of a drag: to
 * make a file that is dropped on a folder (DM_RENDER), and to discard or
 * print what it dragged itself (DM_DISCARDOBJECT, DM_PRINTOBJECT).
 *
 * The code is Warpine's own, from the Presentation Manager Reference's
 * pages of these messages and the PM Guide's "Direct Manipulation".
 */
#define INCL_WINWORKPLACE
#define INCL_WINSTDDRAG
#define INCL_WINWINDOWMGR
#include <os2.h>
#include <stdlib.h>
#include <string.h>
#include <wpfolder.h>
#include <wpfsys.h>
#include "wpsint.h"

/* The object window that waits for one file, and its window word. */
#define RENDER_CLASS "WrpWpsRender"
#define QW_RENDER    0
#define RENDER_RMF   "<DRM_OS2FILE,DRF_UNKNOWN>"

/* A file on its way: where it goes, and whom to tell. */
typedef struct {
    WPFolder *folder;   /* locked */
    HWND      cnr;      /* the view it is shown in, or NULLHANDLE */
    HWND      source;   /* DRAGITEM's hwndItem and ulItemID */
    ULONG     item;
    char      path[CCHMAXPATH];
} RENDER;

/* A file whose source keeps its name to itself, so that it is asked to
 * make the file (the Guide: that prevents native rendering). */
BOOL wrp_wps_is_rendered_by_source( PDRAGITEM it )
{
    return( it && it->hwndItem && !it->hstrSourceName && DrgVerifyRMF( it, "DRM_OS2FILE", NULL ) );
}

static void forget_render( RENDER *r )
{
    _wpUnlockObject( r->folder );
    free( r );
}

static void free_transfer( PDRAGTRANSFER t )
{
    if( t->hstrSelectedRMF ) DrgDeleteStrHandle( t->hstrSelectedRMF );
    if( t->hstrRenderToName ) DrgDeleteStrHandle( t->hstrRenderToName );
    DrgFreeDragtransfer( t );
}

/* The source is done: the file's object made and shown, the source told. */
static void rendered( HWND hwnd, RENDER *r, PDRAGTRANSFER t, USHORT flags )
{
    WPObject *obj = flags & DMFL_RENDEROK ? _wpclsQueryObjectFromPath( _WPFileSystem, r->path ) : NULL;
    if( obj ) {
        wrp_wps_show_in_view( r->cnr, r->folder, obj );
        _wpUnlockObject( obj );
    }
    DrgSendTransferMsg( r->source, DM_ENDCONVERSATION, MPFROMLONG( r->item ),
                        MPFROMLONG( obj ? DMFL_TARGETSUCCESSFUL : DMFL_TARGETFAIL ) );
    if( t ) free_transfer( t );
    WinDestroyWindow( hwnd );
}

static MRESULT EXPENTRY render_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    RENDER *r = (RENDER *)WinQueryWindowPtr( hwnd, QW_RENDER );
    switch( msg ) {
    case DM_RENDERCOMPLETE:
        if( r ) rendered( hwnd, r, (PDRAGTRANSFER)PVOIDFROMMP( mp1 ), SHORT1FROMMP( mp2 ) );
        return( 0 );
    case WM_DESTROY:
        WinSetWindowPtr( hwnd, QW_RENDER, NULL );
        if( r ) forget_render( r );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The file's name in the folder: the one its source suggests. */
static BOOL target_path( WPFolder *folder, PDRAGITEM it, char *path )
{
    char  name[CCHMAXPATH];
    ULONG n;
    if( !it->hstrTargetName || !DrgQueryStrName( it->hstrTargetName, sizeof( name ), name ) || !*name ) return( FALSE );
    /* A name, not a path to somewhere else. */
    if( strpbrk( name, "\\/:" ) ) return( FALSE );
    if( !_wpQueryFilename( (WPFileSystem *)folder, path, TRUE ) ) return( FALSE );
    n = (ULONG)strlen( path );
    if( n + strlen( name ) + 2 > CCHMAXPATH ) return( FALSE );
    if( n && path[n - 1] != '\\' ) strcat( path, "\\" );
    strcat( path, name );
    return( TRUE );
}

/* Ask the source of `it`, dropped on `folder` (shown in `cnr`), to make
 * the file there. TRUE: it will, and the conversation ends without the
 * caller. FALSE: it will not; it may have named the file now, for the
 * target to copy. */
BOOL wrp_wps_ask_to_render( WPFolder *folder, HWND cnr, PDRAGITEM it, USHORT op )
{
    RENDER       *r;
    PDRAGTRANSFER t;
    HWND          hwnd;
    if( !( r = (RENDER *)calloc( 1, sizeof( *r ) ) ) ) return( FALSE );
    if( !target_path( folder, it, r->path ) ) {
        free( r );
        return( FALSE );
    }
    _wpLockObject( folder );
    r->folder = folder;
    r->cnr = cnr;
    r->source = it->hwndItem;
    r->item = it->ulItemID;
    WinRegisterClass( 0, RENDER_CLASS, render_proc, 0, sizeof( PVOID ) );
    hwnd = WinCreateWindow( HWND_OBJECT, RENDER_CLASS, "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    if( !hwnd ) {
        forget_render( r );
        return( FALSE );
    }
    WinSetWindowPtr( hwnd, QW_RENDER, r );
    if( ( t = DrgAllocDragtransfer( 1 ) ) != NULL ) {
        t->hwndClient = hwnd;
        t->pditem = it;
        t->hstrSelectedRMF = DrgAddStrHandle( RENDER_RMF );
        t->hstrRenderToName = DrgAddStrHandle( r->path );
        t->usOperation = op;
        if( LONGFROMMR( DrgSendTransferMsg( it->hwndItem, DM_RENDER, MPFROMP( t ), 0 ) ) ) return( TRUE );
        free_transfer( t );
    }
    WinDestroyWindow( hwnd );
    return( FALSE );
}

/* The source asked to discard all the items of the drag itself, when it
 * offers that (DRM_DISCARD): DRR_SOURCE, DRR_TARGET or DRR_ABORT. */
ULONG wrp_wps_ask_to_discard( PDRAGINFO pdi )
{
    ULONG r;
    if( !DrgVerifyRMF( DrgQueryDragitemPtr( pdi, 0 ), "DRM_DISCARD", NULL ) ) return( DRR_TARGET );
    r = LONGFROMMR( DrgSendTransferMsg( pdi->hwndSource, DM_DISCARDOBJECT, MPFROMP( pdi ), 0 ) );
    return( r == DRR_SOURCE || r == DRR_ABORT ? r : DRR_TARGET );
}

/* The Reference's message page and the Guide's chapter name the mechanism
 * differently. */
BOOL wrp_wps_prints_itself( PDRAGITEM it )
{
    return( DrgVerifyRMF( it, "DRM_PRINT", NULL ) || DrgVerifyRMF( it, "DRM_PRINTOBJECT", NULL ) );
}

/* The source asked to print `it` on the printer `dest` describes. The
 * structure, its strings and its array lie below 4 GB. */
ULONG wrp_wps_ask_to_print( PDRAGINFO pdi, PDRAGITEM it, PPRINTDEST dest )
{
    ULONG r;
    if( !wrp_wps_prints_itself( it ) ) return( DRR_TARGET );
    r = LONGFROMMR( DrgSendTransferMsg( pdi->hwndSource, DM_PRINTOBJECT, MPFROMP( it ), MPFROMP( dest ) ) );
    return( r == DRR_SOURCE || r == DRR_ABORT ? r : DRR_TARGET );
}
