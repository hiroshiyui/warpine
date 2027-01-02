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
typedef struct RENDER {
    struct RENDER *next;     /* in `on_their_way` */
    WPFolder *folder;   /* locked */
    HWND      cnr;      /* the view it is shown in, or NULLHANDLE */
    HWND      source;   /* DRAGITEM's hwndItem and ulItemID */
    ULONG     item;
    PDRAGTRANSFER transfer;  /* what the source was asked with, or NULL */
    ULONG     dir;      /* how much of `path` is the folder and a backslash */
    char      path[CCHMAXPATH];
} RENDER;

/* The files on their way, in a critical section: their names are taken,
 * though the files are not there yet. */
static RENDER *on_their_way;

/* Whether a file is on its way to `path`. */
BOOL wrp_wps_is_on_its_way( const char *path )
{
    const RENDER *r;
    BOOL          is_it = FALSE;
    DosEnterCritSec();
    for( r = on_their_way; r && !is_it; r = r->next ) is_it = stricmp( r->path, path ) == 0;
    DosExitCritSec();
    return( is_it );
}

/* A file whose source keeps its name to itself, so that it is asked to
 * make the file (the Guide: that prevents native rendering). */
BOOL wrp_wps_is_rendered_by_source( PDRAGITEM it )
{
    return( it && it->hwndItem && !it->hstrSourceName && DrgVerifyRMF( it, "DRM_OS2FILE", NULL ) );
}

/* The source of `it` hears that its target is done with it: one that waits
 * for that has a window and the names of the drag until then. Nobody waits
 * for the items of a Workplace view, whose hwndItem is its container. */
void wrp_wps_end_conversation( PDRAGITEM it, BOOL is_taken )
{
    if( it && it->hwndItem )
        WinPostMsg( it->hwndItem, DM_ENDCONVERSATION, MPFROMLONG( it->ulItemID ),
                    MPFROMLONG( is_taken ? DMFL_TARGETSUCCESSFUL : DMFL_TARGETFAIL ) );
}

static void free_transfer( PDRAGTRANSFER t )
{
    if( t->hstrSelectedRMF ) DrgDeleteStrHandle( t->hstrSelectedRMF );
    if( t->hstrRenderToName ) DrgDeleteStrHandle( t->hstrRenderToName );
    DrgFreeDragtransfer( t );
}

static void forget_render( RENDER *r )
{
    RENDER **at;
    DosEnterCritSec();
    for( at = &on_their_way; *at && *at != r; at = &( *at )->next ) {}
    if( *at ) *at = r->next;
    DosExitCritSec();
    if( r->transfer ) free_transfer( r->transfer );
    _wpUnlockObject( r->folder );
    free( r );
}

/* The file's name as the source made it: another one than it was asked
 * for, when the user chose that, but in the same folder. */
static void take_rendered_name( RENDER *r )
{
    char path[CCHMAXPATH];
    if( !DrgQueryStrName( r->transfer->hstrRenderToName, sizeof( path ), path ) ) return;
    if( strnicmp( path, r->path, r->dir ) == 0 && wrp_wps_is_plain_name( path + r->dir ) ) strcpy( r->path, path );
}

/* The source is done: the file's object made and shown, the source told. */
static void rendered( HWND hwnd, RENDER *r, USHORT flags )
{
    WPObject *obj;
    take_rendered_name( r );
    obj = flags & DMFL_RENDEROK ? _wpclsQueryObjectFromPath( _WPFileSystem, r->path ) : NULL;
    if( obj ) {
        wrp_wps_show_in_view( r->cnr, r->folder, obj );
        _wpUnlockObject( obj );
    }
    DrgSendTransferMsg( r->source, DM_ENDCONVERSATION, MPFROMLONG( r->item ),
                        MPFROMLONG( obj ? DMFL_TARGETSUCCESSFUL : DMFL_TARGETFAIL ) );
    WinDestroyWindow( hwnd );
}

static MRESULT EXPENTRY render_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    RENDER *r = (RENDER *)WinQueryWindowPtr( hwnd, QW_RENDER );
    switch( msg ) {
    case DM_RENDERCOMPLETE:
        /* Only for what was asked, whatever else a program sends. */
        if( r && r->transfer && PVOIDFROMMP( mp1 ) == (PVOID)r->transfer ) rendered( hwnd, r, SHORT1FROMMP( mp2 ) );
        return( 0 );
    case WM_DESTROY:
        WinSetWindowPtr( hwnd, QW_RENDER, NULL );
        if( r ) forget_render( r );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The file's name in the folder: the one its source suggests, numbered
 * where the folder has a file of that name or is to get one, as its own
 * copies are. */
static BOOL target_path( WPFolder *folder, PDRAGITEM it, RENDER *r )
{
    char name[CCHMAXPATH], chosen[CCHMAXPATH];
    if( !it->hstrTargetName || !DrgQueryStrName( it->hstrTargetName, sizeof( name ), name ) ) return( FALSE );
    /* A name, not a path to somewhere else. */
    if( !wrp_wps_is_plain_name( name ) ) return( FALSE );
    if( !wrp_wps_free_name_in( folder, name, ( it->fsControl & DC_CONTAINER ) != 0, FALSE, chosen, r->path ) ) return( FALSE );
    r->dir = (ULONG)( strlen( r->path ) - strlen( chosen ) );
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
    BOOL          is_coming;
    if( !( r = (RENDER *)calloc( 1, sizeof( *r ) ) ) ) return( FALSE );
    if( !target_path( folder, it, r ) ) {
        free( r );
        return( FALSE );
    }
    _wpLockObject( folder );
    DosEnterCritSec();
    r->next = on_their_way;
    on_their_way = r;
    DosExitCritSec();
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
        r->transfer = t;
        is_coming = LONGFROMMR( DrgSendTransferMsg( it->hwndItem, DM_RENDER, MPFROMP( t ), 0 ) ) != 0;
        /* The window is gone when the source was done before it answered,
         * whatever it says then. */
        if( is_coming || !WinIsWindow( 0, hwnd ) ) return( TRUE );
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
