/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpfolder.c - WPFolder and M_WPFolder (ADR-0129): a directory's object
 * and its content list. The code is Warpine's own.
 *
 * - The content list holds objects, in the order they came: wpPopulate's
 *   (the directory's entries, each locked as the Reference says) and those
 *   wpAddToContent added. An object leaves it when it is deleted, made
 *   dormant or taken out (wpDeleteFromContent); one wpPopulate locked is
 *   unlocked then.
 * - wpFree deletes the contents first (wpDeleteContents, as the Reference
 *   says), then the directory.
 * - Views (ADR-0129 addendum): the icon (OPEN_CONTENTS, the default), tree
 *   and details views are frames whose client holds a WC_CONTAINER of the
 *   content's records (wpCnrInsertObject). Enter opens a record's object,
 *   the context menu is the object's (or the folder's) pop-up menu, Close
 *   takes the records out.
 * - Icon positions (ADR-0129 addendum): the directory's .ICONPOS EA holds
 *   an EAT_BINARY value of ICONPOS entries (each a POINTL, then the
 *   object's wpIdentify string with its NUL). The icon view places each
 *   record at its saved position, else where ICONPOS= set it up, else
 *   where CM_ARRANGE put it, and stores every record's position when it
 *   closes. The EA's layout is Warpine's own.
 * - Sorting and the Sort settings page (ADR-0144): see "Sorting" below.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#define INCL_DOSERRORS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "wpfolder.ih"
#include "wpsint.h"

/* The longest qualified name, its NUL included. */
#define MAX_PATH 260

typedef struct WrpFolderItem {
    struct WrpFolderItem *next;
    struct WrpFolderItem *prev;
    WPObject             *obj;
    BOOL                  locked;
} WrpFolderItem;

/* A content list is read and changed in the critical section, as the
 * other lists the classes share between threads (code review 2026-12-12:
 * two threads adding one object listed it twice, and a walk could follow
 * an item just freed). No method is called inside it: the lock an item
 * held is given back after (drop_item_locked's answer). */

/* The caller is in the critical section. */
static WrpFolderItem *find_item( WPFolderData *somThis, WPObject *obj )
{
    WrpFolderItem *i;
    for( i = (WrpFolderItem *)_first; i; i = i->next ) if( i->obj == obj ) return( i );
    return( 0 );
}

/* The folders that list something, from their first listing to the end of
 * their wpUnInitData, when the list is empty: a folder leaves the live list
 * at the start of its teardown but keeps its list until then, so a child
 * freed meanwhile must still find it (pre-release review of v0.0.37). In
 * the critical section. */
typedef struct WrpFolderReg {
    struct WrpFolderReg *next;
    WPFolder            *folder;
} WrpFolderReg;
static WrpFolderReg *listing_folders;

static BOOL registered_locked( WPFolder *f )
{
    WrpFolderReg *r;
    for( r = listing_folders; r; r = r->next ) if( r->folder == f ) return( TRUE );
    return( FALSE );
}

static void unregister_folder( WPFolder *f )
{
    WrpFolderReg **link, *gone = 0;
    DosEnterCritSec();
    for( link = &listing_folders; *link; link = &( *link )->next ) {
        if( ( *link )->folder == f ) {
            gone = *link;
            *link = gone->next;
            break;
        }
    }
    DosExitCritSec();
    if( gone ) SOMFree( gone );
}

/* `obj` listed in `folder` (`locked`: the listing holds a lock the caller
 * took). The lock is settled here, in the critical section: kept by a new
 * listing, given back for one already listed, nothing for an object freed
 * meanwhile (its locks went with it), so no caller gives a lock back to an
 * object made since at a freed one's address (pre-release review). */
typedef enum { LIST_ADD, LIST_MOVE, LIST_POPULATE } ListHow;
static void drop_item_locked( WPFolderData *somThis, WrpFolderItem *i );

/* LIST_MOVE also takes `obj` out of every other folder's list and records
 * `folder` as its folder, in the same critical section, so two threads
 * moving or locating one object leave it in one list (the last one's;
 * ADR-0191 rule 8, libwps lifetime addendum). */
static BOOL place_item( WPFolder *folder, WPObject *obj, BOOL locked, ListHow how )
{
    WPFolderData  *somThis = WPFolderGetData( folder );
    WrpFolderItem *i;
    WrpFolderReg  *reg, *r;
    BOOL           added = FALSE;
    if( !obj || !( i = (WrpFolderItem *)SOMMalloc( sizeof( *i ) ) ) ) return( FALSE );
    if( !( reg = (WrpFolderReg *)SOMMalloc( sizeof( *reg ) ) ) ) { SOMFree( i ); return( FALSE ); }
    i->obj = obj;
    i->locked = locked;
    i->next = 0;
    reg->folder = folder;
    DosEnterCritSec();
    if( !registered_locked( folder ) ) {
        reg->next = listing_folders;
        listing_folders = reg;
        reg = 0;
    }
    /* Only a live object is listed: another thread's wpFree may have freed
     * one between its look-up and here (a lock keeps an object from going
     * dormant, not from being deleted; round three's threads check found
     * a populate listing a freed object). The live list is compared by
     * address, the object not read. */
    if( how == LIST_MOVE && wrp_wps_live_locked( obj ) ) {
        WrpFolderItem *was;
        for( r = listing_folders; r; r = r->next ) {
            WPFolderData *other = WPFolderGetData( r->folder );
            if( r->folder != folder && ( was = find_item( other, obj ) ) != 0 ) drop_item_locked( other, was );
        }
        wrp_wps_set_folder_locked( obj, folder );
    }
    /* A populate found the object by its path before another thread moved
     * it elsewhere: the move recorded its new folder in this critical
     * section, so it is not listed here again (ADR-0191 addendum
     * 2026-12-13). */
    if( how == LIST_POPULATE && wrp_wps_live_locked( obj ) ) {
        WPFolder *now = wrp_wps_folder_of_locked( obj );
        if( now && now != folder ) {
            if( locked ) wrp_wps_unlock_live_locked( obj );
            locked = FALSE;
            obj = 0;
        }
    }
    if( obj && wrp_wps_live_locked( obj ) && !find_item( somThis, obj ) ) {
        i->prev = (WrpFolderItem *)_last;
        if( _last ) ( (WrpFolderItem *)_last )->next = i;
        else _first = i;
        _last = i;
        added = TRUE;
        /* The caller's lock is the listing's now, held for no thread, so
         * another thread's wpFree does not wait for it. */
        if( locked ) wrp_wps_lock_to_listing_locked( obj );
    } else if( obj && locked && wrp_wps_live_locked( obj ) ) {
        wrp_wps_unlock_live_locked( obj );
    }
    DosExitCritSec();
    if( !added ) SOMFree( i );
    if( reg ) SOMFree( reg );
    return( added );
}

static BOOL add_item( WPFolder *folder, WPObject *obj, BOOL locked )
{
    return( place_item( folder, obj, locked, LIST_ADD ) );
}

/* `obj` moved into `folder`'s list and nowhere else, its folder recorded
 * (`locked`: the listing holds the caller's lock, settled as add_item
 * settles it). FALSE when it was listed there already or is no longer
 * live. */
BOOL wrp_wps_move_content( WPFolder *folder, WPObject *obj, BOOL locked )
{
    BOOL added = place_item( folder, obj, locked, LIST_MOVE );
    WRP_WPS_CHECK( "wpMoveObject (lists)" );
    return( added );
}

/* Item `i` out of the list, in the critical section, the lock it held
 * given back there (no call on the object, which no one can free while the
 * critical section is held). */
static void drop_item_locked( WPFolderData *somThis, WrpFolderItem *i )
{
    if( i->locked ) wrp_wps_unlock_listed_locked( i->obj );
    if( i->prev ) i->prev->next = i->next;
    else _first = i->next;
    if( i->next ) i->next->prev = i->prev;
    else _last = i->prev;
    SOMFree( i );
}

/* The directory's entries, one call per entry (its qualified name and
 * whether it is a directory); `.` and `..` left out. */
static void each_entry( WPFolder *somSelf, void ( *f )( WPFolder *, const char *, BOOL, void * ), void *arg )
{
    char         dir[MAX_PATH], pattern[MAX_PATH + 2], path[MAX_PATH];
    ULONG        cb = sizeof( dir ), n = 1;
    size_t       len;
    HDIR         h = HDIR_CREATE;
    FILEFINDBUF3 fb;
    APIRET       rc;
    if( !_wpQueryRealName( somSelf, dir, &cb, TRUE ) ) return;
    len = strlen( dir );
    if( len && dir[len - 1] == '\\' ) dir[--len] = '\0';
    if( len + 3 > sizeof( pattern ) ) return;
    memcpy( pattern, dir, len );
    memcpy( pattern + len, "\\*", 3 );
    rc = DosFindFirst( pattern, &h, FILE_DIRECTORY | FILE_HIDDEN | FILE_SYSTEM | FILE_READONLY | FILE_ARCHIVED,
                       &fb, sizeof( fb ), &n, FIL_STANDARD );
    while( rc == NO_ERROR && n ) {
        size_t name = strlen( fb.achName );
        if( strcmp( fb.achName, "." ) != 0 && strcmp( fb.achName, ".." ) != 0 && len + 1 + name < sizeof( path ) ) {
            memcpy( path, dir, len );
            path[len] = '\\';
            memcpy( path + len + 1, fb.achName, name + 1 );
            f( somSelf, path, ( fb.attrFile & FILE_DIRECTORY ) != 0, arg );
        }
        n = 1;
        rc = DosFindNext( h, &fb, sizeof( fb ), &n );
    }
    if( h != HDIR_CREATE ) DosFindClose( h );
}

/* ---- WPFolder ---- */

struct populating { BOOL folders_only; };

static void populate_one( WPFolder *somSelf, const char *path, BOOL directory, void *arg )
{
    WPObject *obj;
    if( ( (struct populating *)arg )->folders_only && !directory ) return;
    /* The object comes locked; one already listed keeps its one lock. */
    if( !( obj = _wpclsQueryObjectFromPath( _WPFileSystem, (PSZ)path ) ) ) return;
    /* Not listed (already listed, or freed by another thread since its
     * look-up): its lock back without a method call on a freed object
     * (round three's review); nor one moved elsewhere meanwhile. */
    place_item( somSelf, obj, TRUE, LIST_POPULATE );
}

SOM_Scope BOOL SOMLINK wpfo_wpPopulate( WPFolder *somSelf, ULONG ulReserved, PSZ pszPath, BOOL fFoldersOnly )
{
    WPFolderData     *somThis = WPFolderGetData( somSelf );
    struct populating p;
    ULONG             flags;
    (void)ulReserved;
    (void)pszPath;
    /* The flags read and set in the critical section, as
     * wpModifyFldrFlags changes them (code review, round five). */
    DosEnterCritSec();
    flags = _flags;
    DosExitCritSec();
    if( flags & FOI_POPULATEDWITHALL ) return( TRUE );
    if( fFoldersOnly && ( flags & FOI_POPULATEDWITHFOLDERS ) ) return( TRUE );
    p.folders_only = fFoldersOnly;
    each_entry( somSelf, populate_one, &p );
    /* The abstract objects recorded in it (ADR-0130 addendum). */
    if( !fFoldersOnly ) wrp_wps_add_located( somSelf );
    DosEnterCritSec();
    _flags |= fFoldersOnly ? FOI_POPULATEDWITHFOLDERS : ( FOI_POPULATEDWITHALL | FOI_POPULATEDWITHFOLDERS );
    DosExitCritSec();
    return( TRUE );
}

SOM_Scope WPObject *SOMLINK wpfo_wpQueryContent( WPFolder *somSelf, WPObject *Object, ULONG ulOption )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i;
    WPObject      *found;
    DosEnterCritSec();
    switch( ulOption ) {
    case QC_FIRST: found = _first ? ( (WrpFolderItem *)_first )->obj : 0; break;
    case QC_LAST:  found = _last ? ( (WrpFolderItem *)_last )->obj : 0; break;
    case QC_NEXT:  found = ( i = find_item( somThis, Object ) ) && i->next ? i->next->obj : 0; break;
    default:       found = 0; break;
    }
    DosExitCritSec();
    return( found );
}

static BOOL icon_layout( HWND cnr );
static BOOL included( WPFolder *somSelf, WPObject *obj );

/* An icon view's cell for a record placed without a position (Warpine's
 * own, unverified): a column's width and a row's height in pels. */
#define FREE_CELL_CX 80
#define FREE_CELL_CY 48

/* A free place in icon view cnr for a record added without a position:
 * one row below the lowest icon at the left edge, or one column right of
 * the rightmost when that row would leave the view. (0, top row) in an
 * empty view. */
static void free_icon_place( HWND cnr, PMINIRECORDCORE added, PPOINTL at )
{
    PMINIRECORDCORE rec;
    RECTL           r;
    LONG            low = 0, right = 0;
    BOOL            any = FALSE;
    WinQueryWindowRect( cnr, &r );
    for( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
         rec && rec != (PMINIRECORDCORE)-1;
         rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        if( rec == added ) continue;
        if( !any || rec->ptlIcon.y < low ) low = rec->ptlIcon.y;
        if( !any || rec->ptlIcon.x > right ) right = rec->ptlIcon.x;
        any = TRUE;
    }
    at->x = 0;
    at->y = r.yTop - r.yBottom - FREE_CELL_CY;
    if( !any ) return;
    if( low - FREE_CELL_CY >= 0 ) {
        at->y = low - FREE_CELL_CY;
    } else {
        at->x = right + FREE_CELL_CX;
        at->y = low;
    }
}

/* Whether obj has a record in container cnr. */
static BOOL has_record( WPObject *obj, HWND cnr )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( obj, USAGE_RECORD, u ) ) != NULL ) {
        if( ( (PRECORDITEM)( u + 1 ) )->hwndCnr == cnr ) return( TRUE );
    }
    return( FALSE );
}

/* Object, just listed in the folder, shown in each of its open views that
 * shows it (folders only in the tree view, the Include page's criteria in
 * the others): at the next icon position when one is set (a drop's
 * point), else at a free place in a free-form icon view. A view that has
 * its record already keeps it (wpCnrInsertObject gives that back), so a
 * view filling itself, or a drop showing its result, shows it once. */
static void show_in_views( WPFolder *somSelf, WPObject *obj )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM       v = (PVIEWITEM)( u + 1 );
        BOOL            tree = v->view == OPEN_TREE;
        PPOINTL         next = v->view == OPEN_CONTENTS ? _wpQueryNextIconPos( somSelf ) : NULL;
        PMINIRECORDCORE rec;
        BOOL            had;
        if( !v->hwndCnr ) continue;
        if( tree ? !_somIsA( obj, _WPFolder ) : !included( somSelf, obj ) ) continue;
        had = has_record( obj, v->hwndCnr );
        if( !( rec = _wpCnrInsertObject( obj, v->hwndCnr, next, NULL, NULL ) ) || had ) continue;
        if( tree ) wrp_wps_tree_children( v->hwndCnr, rec );
        else if( v->view == OPEN_CONTENTS && !next && icon_layout( v->hwndCnr ) ) {
            free_icon_place( v->hwndCnr, rec, &rec->ptlIcon );
            WinSendMsg( v->hwndCnr, CM_INVALIDATERECORD, MPFROMP( &rec ), MPFROM2SHORT( 1, CMA_REPOSITION ) );
        }
    }
}

/* Listed, and shown in the folder's open views (a program's own object
 * appears in them as the Workplace Shell's do; round eight S1). */
SOM_Scope BOOL SOMLINK wpfo_wpAddToContent( WPFolder *somSelf, WPObject *Object )
{
    BOOL added = add_item( somSelf, Object, FALSE );
    WRP_WPS_CHECK( "wpAddToContent" );
    if( added ) show_in_views( somSelf, Object );
    return( added );
}

/* `obj`, locked by the caller, listed in `folder` holding that lock: it
 * is given back when the object leaves the list (drop_item). FALSE when
 * it was listed already or is no longer live (its lock settled inside,
 * add_item: the caller gives nothing back). The public wpAddToContent
 * lists without a lock, as the move paths pass
 * objects they did not lock (ADR-0191 rule 8; code review 2026-12-12:
 * the internal callers' locks leaked). */
BOOL wrp_wps_add_content_locked( WPFolder *folder, WPObject *obj )
{
    BOOL added = add_item( folder, obj, TRUE );
    WRP_WPS_CHECK( "wpAddToContent (locked)" );
    return( added );
}

SOM_Scope BOOL SOMLINK wpfo_wpDeleteFromContent( WPFolder *somSelf, WPObject *Object )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i;
    BOOL           found;
    DosEnterCritSec();
    if( ( found = ( i = find_item( somThis, Object ) ) != 0 ) ) drop_item_locked( somThis, i );
    DosExitCritSec();
    WRP_WPS_CHECK( "wpDeleteFromContent" );
    return( found );
}

/* ---- Invariants (wrp_wps_check_invariants, wpsint.h) ---- */

typedef struct WrpCheck {
    char     *why;
    ULONG     cb;
    WPObject *target;   /* check_locks: the object whose holds are counted */
    ULONG     holds;
} WrpCheck;

static BOOL broken( WrpCheck *c, const char *what, const void *p )
{
    if( c->why && c->cb ) snprintf( c->why, c->cb, "%s (%p)", what, p );
    return( FALSE );
}

/* Every live object, in the critical section. The awake lists' objects
 * are checked to be live SOM objects (somIsObj), not to be in the live
 * list: an object leaves that at the start of somDestruct, before a file
 * object leaves the awake files. */
static BOOL each_awake( BOOL ( *f )( WPObject *, void * ), void *arg )
{
    return( wrp_wps_each_live_locked( f, arg ) );
}

/* An object of an awake list is live. */
static BOOL check_alive( WPObject *obj, void *arg )
{
    return( somIsObj( obj ) || broken( (WrpCheck *)arg, "an awake object is not a live object", obj ) );
}

/* An awake object is live; a folder's list is linked both ways and lists
 * live objects. */
static BOOL check_object( WPObject *obj, void *arg )
{
    WrpCheck      *c = (WrpCheck *)arg;
    WPFolderData  *somThis;
    WrpFolderItem *i, *prev = 0;
    if( !somIsObj( obj ) ) return( broken( c, "an awake object is not a live object", obj ) );
    if( !_somIsA( obj, _WPFolder ) ) return( TRUE );
    somThis = WPFolderGetData( (WPFolder *)obj );
    for( i = (WrpFolderItem *)_first; i; prev = i, i = i->next ) {
        if( i->prev != prev ) return( broken( c, "a content list's back link is wrong", obj ) );
        /* Freed, never listed: an object being torn down on another thread
         * stays listed until its teardown takes it out, which a check
         * there may see; add_item lists no object that is not live. */
        if( !somIsObj( i->obj ) )
            return( broken( c, "a folder lists an object that is not live", i->obj ) );
        if( wrp_wps_folder_of_locked( i->obj ) && wrp_wps_folder_of_locked( i->obj ) != (WPFolder *)obj )
            return( broken( c, "a folder lists an object that names another folder as its own", i->obj ) );
    }
    if( (WrpFolderItem *)_last != prev ) return( broken( c, "a content list's last item is wrong", obj ) );
    return( TRUE );
}

/* The lists of folder `obj` holding a lock on c->target, added up. */
static BOOL count_holds( WPObject *obj, void *arg )
{
    WrpCheck      *c = (WrpCheck *)arg;
    WrpFolderItem *i;
    if( !_somIsA( obj, _WPFolder ) ) return( TRUE );
    for( i = (WrpFolderItem *)WPFolderGetData( (WPFolder *)obj )->first; i; i = i->next ) {
        if( i->obj == c->target && i->locked ) c->holds++;
    }
    return( TRUE );
}

/* `obj`'s lock count covers the listings holding a lock on it. */
static BOOL check_locks( WPObject *obj, void *arg )
{
    WrpCheck *c = (WrpCheck *)arg;
    c->target = obj;
    c->holds = 0;
    each_awake( count_holds, c );
    if( c->holds > wrp_wps_lock_count( obj ) ) return( broken( c, "listings hold more locks than the object has", obj ) );
    if( c->holds != wrp_wps_listed_locks( obj ) ) return( broken( c, "the listings' locks are not the ones counted for them", obj ) );
    return( TRUE );
}

#ifdef WRP_WPS_CHECKED
void wrp_wps_checked( const char *where )
{
    char why[160];
    if( wrp_wps_check_invariants( why, sizeof( why ) ) ) return;
    printf( "libwps: %s broke an invariant: %s\n", where, why );
    DosExit( EXIT_PROCESS, 3 );
}
#endif

BOOL wrp_wps_check_invariants( char *why, ULONG cb )
{
    WrpCheck  c;
    WPObject *dead;
    BOOL      ok;
    c.why = why;
    c.cb = cb;
    if( why && cb ) why[0] = '\0';
    DosEnterCritSec();
    ok = wrp_wps_each_awake_locked( check_alive, &c ) && wrp_wps_each_file_locked( check_alive, &c )
         && each_awake( check_object, &c ) && each_awake( check_locks, &c );
    if( ok && ( dead = wrp_wps_views_dead_locked() ) ) ok = broken( &c, "a view keeps an object that is not live", dead );
    DosExitCritSec();
    return( ok );
}

/* ---- An object's teardown leaves every list (round three's review) ---- */

/* A dying object out of every folder that lists it, whether it names that
 * folder or not (one listed by the public wpAddToContent names none), the
 * folders found in their own registry (a folder being torn down keeps its
 * list until its wpUnInitData and stays there until then), with no method
 * call: the locks the listings held are given back in the critical section,
 * and the object's folder is cleared, so wpUnInitData does not walk again. */
void wrp_wps_unlist_everywhere( WPObject *obj )
{
    WrpFolderReg  *r;
    WrpFolderItem *i;
    DosEnterCritSec();
    for( r = listing_folders; r; r = r->next ) {
        WPFolderData *somThis = WPFolderGetData( r->folder );
        if( ( i = find_item( somThis, obj ) ) != 0 ) drop_item_locked( somThis, i );
    }
    wrp_wps_set_folder_locked( obj, 0 );
    DosExitCritSec();
}

/* A folder going: no live object names it as its folder any more (an
 * abstract object made "in" it but never listed named it still). */
static BOOL forget_folder( WPObject *o, void *arg )
{
    wrp_wps_unset_folder_locked( o, (WPFolder *)arg );
    return( TRUE );
}

static void note_folder( WPFolder *somSelf, const char *path, BOOL directory, void *arg )
{
    (void)somSelf;
    (void)path;
    if( directory ) *(BOOL *)arg = TRUE;
}

SOM_Scope BOOL SOMLINK wpfo_wpContainsFolders( WPFolder *somSelf, PBOOL pfSubFolders )
{
    BOOL found = FALSE;
    if( !pfSubFolders ) return( FALSE );
    each_entry( somSelf, note_folder, &found );
    *pfSubFolders = found;
    return( TRUE );
}

/* Every object of the folder deleted (populated first); NO_DELETE when
 * one is refused, the others deleted all the same. */
SOM_Scope ULONG SOMLINK wpfo_wpDeleteContents( WPFolder *somSelf, ULONG fConfirmations )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i;
    WPObject     **objs;
    ULONG          count = 0, k, rc = OK_DELETE;
    _wpPopulate( somSelf, 0, 0, FALSE );
    DosEnterCritSec();
    for( i = (WrpFolderItem *)_first; i; i = i->next ) count++;
    DosExitCritSec();
    if( !count ) return( OK_DELETE );
    if( !( objs = (WPObject **)SOMMalloc( count * sizeof( *objs ) ) ) ) return( NO_DELETE );
    /* A list grown meanwhile is taken up to `count`. */
    DosEnterCritSec();
    /* Each locked as it is copied: another thread may free an object
     * listed without a lock before its turn comes (code review
     * 2026-12-12). */
    for( k = 0, i = (WrpFolderItem *)_first; i && k < count; i = i->next ) {
        /* One another thread is freeing is left to that thread. */
        if( wrp_wps_lock_live_locked( i->obj ) ) objs[k++] = i->obj;
    }
    count = k;
    DosExitCritSec();
    for( k = 0; k < count; k++ ) {
        /* Deleting takes the object out of this list; one refused keeps
         * the lock taken for it no longer. */
        if( _wpDelete( objs[k], fConfirmations ) != OK_DELETE ) {
            rc = NO_DELETE;
            _wpUnlockObject( objs[k] );
        }
    }
    SOMFree( objs );
    return( rc );
}

SOM_Scope ULONG SOMLINK wpfo_wpQueryFldrFlags( WPFolder *somSelf )
{
    return( WPFolderGetData( somSelf )->flags );
}

/* Several threads populate and modify one folder (ADR-0191 rule 8). */
SOM_Scope BOOL SOMLINK wpfo_wpModifyFldrFlags( WPFolder *somSelf, ULONG ulFlags, ULONG ulFlagMask )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    DosEnterCritSec();
    _flags = ( _flags & ~ulFlagMask ) | ( ulFlags & ulFlagMask );
    DosExitCritSec();
    return( TRUE );
}

/* The list let go; its objects stay awake (those wpPopulate locked are
 * unlocked). */
SOM_Scope void SOMLINK wpfo_wpUnInitData( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i;
    /* Its objects stop naming it as their folder (ADR-0191 rule 8), in the
     * critical section with no method called (a child freed on another
     * thread unlinks itself meanwhile). */
    DosEnterCritSec();
    for( i = (WrpFolderItem *)_first; i; i = i->next ) wrp_wps_unset_folder_locked( i->obj, somSelf );
    wrp_wps_each_live_locked( forget_folder, somSelf );
    DosExitCritSec();
    DosEnterCritSec();
    while( _first ) drop_item_locked( somThis, (WrpFolderItem *)_first );
    _flags = 0;
    DosExitCritSec();
    /* Its list empty, it leaves the registry of listing folders. */
    unregister_folder( somSelf );
    _wpFreeIconPosData( somSelf );
    if( _sortInfo ) SOMFree( _sortInfo );
    _sortInfo = NULL;
    if( _look ) SOMFree( _look );
    _look = NULL;
    WPFolder_parent_WPFileSystem_wpUnInitData( somSelf );
}

/* The contents first, then the directory. */
SOM_Scope BOOL SOMLINK wpfo_wpFree( WPFolder *somSelf )
{
    if( !wrp_wps_free_begin( (WPObject *)somSelf ) ) return( FALSE );
    if( _wpDeleteContents( somSelf, 0 ) != OK_DELETE ) {
        wrp_wps_free_abort( (WPObject *)somSelf );
        return( FALSE );
    }
    return( WPFolder_parent_WPFileSystem_wpFree( somSelf ) );
}

/* ---- WPFolder: icon positions ---- */

#define ICONPOS_EA  ".ICONPOS"
#define EAT_BINARY_ 0xFFFE
/* An entry's size: the point, the identity and its NUL. */
#define ICONPOS_ENTRY( id ) ( (ULONG)sizeof( POINTL ) + (ULONG)strlen( id ) + 1 )

static BOOL folder_path( WPFolder *somSelf, char *path )
{
    ULONG cb = MAX_PATH;
    return( _wpQueryRealName( somSelf, path, &cb, TRUE ) );
}

SOM_Scope BOOL SOMLINK wpfo_wpInitIconPosData( WPFolder *somSelf )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    char           path[MAX_PATH];
    unsigned char *v;
    ULONG          len = 0;
    USHORT         type, size;
    _wpFreeIconPosData( somSelf );
    if( !folder_path( somSelf, path ) ) return( FALSE );
    /* No EA: no saved positions. */
    if( !( v = wrp_wps_read_ea( path, ICONPOS_EA, &len ) ) ) return( TRUE );
    if( len < 4 ) { SOMFree( v ); return( FALSE ); }
    memcpy( &type, v, 2 );
    memcpy( &size, v + 2, 2 );
    if( type != EAT_BINARY_ || (ULONG)size + 4 > len || !size || !( _iconPos = SOMMalloc( size ) ) ) {
        SOMFree( v );
        return( FALSE );
    }
    memcpy( _iconPos, v + 4, size );
    _iconPosSize = size;
    SOMFree( v );
    return( TRUE );
}

SOM_Scope void SOMLINK wpfo_wpFreeIconPosData( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    if( _iconPos ) SOMFree( _iconPos );
    _iconPos = NULL;
    _iconPosSize = 0;
}

SOM_Scope BOOL SOMLINK wpfo_wpStoreIconPosData( WPFolder *somSelf, PICONPOS pIconPos, ULONG cbSize )
{
    char           path[MAX_PATH];
    unsigned char *v;
    USHORT         type = EAT_BINARY_, size = (USHORT)cbSize;
    BOOL           ok;
    if( !folder_path( somSelf, path ) || ( cbSize && !pIconPos ) || cbSize + 4 > WRP_WPS_MAX_EA_VALUE ) return( FALSE );
    if( !cbSize ) return( wrp_wps_write_ea( path, ICONPOS_EA, NULL, 0 ) );
    if( !( v = (unsigned char *)SOMMalloc( cbSize + 4 ) ) ) return( FALSE );
    memcpy( v, &type, 2 );
    memcpy( v + 2, &size, 2 );
    memcpy( v + 4, pIconPos, cbSize );
    ok = wrp_wps_write_ea( path, ICONPOS_EA, v, cbSize + 4 );
    SOMFree( v );
    return( ok );
}

SOM_Scope BOOL SOMLINK wpfo_wpQueryIconPosition( WPFolder *somSelf, PSZ pszIdentity, PPOINTL pptl, PULONG pIndex )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    ULONG         at = 0;
    (void)pIndex;
    if( !pszIdentity || !pptl ) return( FALSE );
    if( !_iconPos && !_wpInitIconPosData( somSelf ) ) return( FALSE );
    while( _iconPos && at + sizeof( POINTL ) < _iconPosSize ) {
        PICONPOS e = (PICONPOS)( (PBYTE)_iconPos + at );
        ULONG    room = _iconPosSize - at - (ULONG)sizeof( POINTL );
        size_t   n = strnlen( e->szIdentity, room );
        if( n == room ) break; /* no NUL: the rest is not an entry */
        if( strcmp( e->szIdentity, pszIdentity ) == 0 ) {
            memcpy( pptl, &e->ptlIcon, sizeof( POINTL ) );
            return( TRUE );
        }
        at += (ULONG)sizeof( POINTL ) + (ULONG)n + 1;
    }
    return( FALSE );
}

SOM_Scope PPOINTL SOMLINK wpfo_wpQueryNextIconPos( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    /* nextX and nextY are adjacent LONGs in the instance data: a POINTL. */
    return( _nextSet ? (PPOINTL)&_nextX : NULL );
}

SOM_Scope BOOL SOMLINK wpfo_wpSetNextIconPos( WPFolder *somSelf, PPOINTL pptl )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    _nextSet = pptl != NULL;
    if( pptl ) {
        _nextX = pptl->x;
        _nextY = pptl->y;
    }
    return( TRUE );
}

/* ---- WPFolder: views ---- */

#define FOLDER_VIEW_CLASS "WrpFolderView"
/* The view client's window words: the folder, the view, the object whose
 * pop-up menu is up. */
#define QW_FOLDER   0
#define QW_VIEW     4
#define QW_MENU_OBJ 8
/* QW_MENU_OBJ for a pop-up whose object has no serial (a guest class whose
 * wpInitData does not call its parent's): its commands are dropped. */
#define MENU_OBJ_UNKNOWN 0xFFFFFFFFUL
#define FOLDER_VIEW_WORDS 12
/* The container's identity in the client. */
#define FOLDER_CNR_ID 1

/* The view's container: the client's child. */
static HWND view_cnr( HWND client )
{
    return( WinWindowFromID( client, FOLDER_CNR_ID ) );
}

/* Every object of the folder with a record in cnr takes it out. */
static void empty_view( WPFolder *folder, HWND cnr )
{
    PMINIRECORDCORE rec;
    while( ( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) ) ) != NULL
           && rec != (PMINIRECORDCORE)-1 ) {
        WPObject       *obj = (WPObject *)OBJECT_FROM_PREC( rec );
        PMINIRECORDCORE child;
        /* A tree's children first (their own objects). */
        while( ( child = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ),
                                                      MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ) ) != NULL
               && child != (PMINIRECORDCORE)-1 ) {
            if( !_wpCnrRemoveObject( (WPObject *)OBJECT_FROM_PREC( child ), cnr ) ) break;
        }
        if( !obj || !_wpCnrRemoveObject( obj, cnr ) ) break;
    }
    (void)folder;
}

static void store_icons( WPFolder *somSelf, HWND cnr );

/* ---- WPFolder: drag and drop ---- */

/* The operation a drag asks for: DO_DEFAULT is a move. */
static USHORT drag_operation( PDRAGINFO pdrgInfo )
{
    return( pdrgInfo->usOperation == DO_DEFAULT ? DO_MOVE : pdrgInfo->usOperation );
}

/* Objects of this process dragged over the folder: each may be moved,
 * copied or shadowed into it (not the folder onto itself, nor an object
 * whose style refuses the operation). */
SOM_Scope MRESULT SOMLINK wpfo_wpDragOver( WPFolder *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    USHORT op, i, n;
    (void)hwndCnr;
    if( !pdrgInfo ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    op = drag_operation( pdrgInfo );
    if( op != DO_MOVE && op != DO_COPY && op != DO_LINK ) return( MRFROM2SHORT( DOR_NODROPOP, 0 ) );
    n = (USHORT)DrgQueryDragitemCount( pdrgInfo );
    if( n == 0 ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    for( i = 0; i < n; i++ ) {
        PDRAGITEM it = DrgQueryDragitemPtr( pdrgInfo, i );
        BOOL      awoken;
        WPObject *obj = wrp_wps_drag_object( pdrgInfo, it, &awoken );
        USHORT    reply = DOR_DROP;
        if( !obj ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
        if( obj == (WPObject *)somSelf ) reply = DOR_NODROP;
        /* Another process's object: copied or shadowed (round eight S8). */
        else if( op == DO_MOVE && wrp_wps_drag_is_foreign( pdrgInfo, it ) ) reply = DOR_NODROPOP;
        else if( ( op == DO_MOVE && !( it->fsSupportedOps & DO_MOVEABLE ) )
                 || ( op == DO_COPY && !( it->fsSupportedOps & DO_COPYABLE ) ) ) reply = DOR_NODROPOP;
        if( awoken ) _wpUnlockObject( obj );
        if( reply != DOR_DROP ) return( MRFROM2SHORT( reply, op ) );
    }
    return( MRFROM2SHORT( DOR_DROP, op ) );
}

/* Container `cnr` is a view of `folder`'s content showing `obj` (the tree
 * view shows only folders). */
static BOOL view_shows( HWND cnr, WPFolder *folder, WPObject *obj )
{
    HWND client = WinQueryWindow( cnr, QW_PARENT );
    char cls[32];
    if( !cnr || !WinQueryClassName( client, sizeof( cls ), cls ) || strcmp( cls, FOLDER_VIEW_CLASS ) != 0 ) return( FALSE );
    if( (WPFolder *)WinQueryWindowPtr( client, QW_FOLDER ) != folder ) return( FALSE );
    return( WinQueryWindowULong( client, QW_VIEW ) != OPEN_TREE || _somIsA( obj, _WPFolder ) );
}

/* An object dropped on the folder: moved, copied or shadowed into it. A
 * moved object leaves the container it was dragged from; the result shows
 * in hwndCnr when that is a view of this folder, at the next icon position
 * (wpSetNextIconPos: where it was dropped). */
SOM_Scope MRESULT SOMLINK wpfo_wpDrop( WPFolder *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    BOOL      awoken;
    WPObject *obj = wrp_wps_drag_object( pdrgInfo, pdrgItem, &awoken ), *result = NULL;
    USHORT    op;
    if( !obj ) return( (MRESULT)RC_DROP_ERROR );
    if( obj == (WPObject *)somSelf ) {
        if( awoken ) _wpUnlockObject( obj );
        return( (MRESULT)RC_DROP_ERROR );
    }
    op = drag_operation( pdrgInfo );
    if( op == DO_MOVE && wrp_wps_drag_is_foreign( pdrgInfo, pdrgItem ) ) op = 0;
    switch( op ) {
    case DO_MOVE: result = _wpMoveObject( obj, somSelf ) ? obj : NULL; break;
    case DO_COPY: result = _wpCopyObject( obj, somSelf, FALSE ); break;
    case DO_LINK: result = _wpCreateShadowObject( obj, somSelf, FALSE ); break;
    }
    if( result ) {
        if( op == DO_MOVE && pdrgItem->hwndItem ) _wpCnrRemoveObject( obj, pdrgItem->hwndItem );
        if( view_shows( hwndCnr, somSelf, result ) ) _wpCnrInsertObject( result, hwndCnr, _wpQueryNextIconPos( somSelf ), NULL, NULL );
    }
    if( awoken ) _wpUnlockObject( obj );
    return( (MRESULT)( result ? RC_DROP_ITEMCOMPLETE : RC_DROP_ERROR ) );
}

/* The next selected record of cnr after `after` (NULL: the first). */
static PMINIRECORDCORE next_selected( HWND cnr, PMINIRECORDCORE after )
{
    PMINIRECORDCORE r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMP( after ? after : (PMINIRECORDCORE)CMA_FIRST ),
                                                     MPFROMSHORT( CRA_SELECTED ) );
    return( r == (PMINIRECORDCORE)-1 ? NULL : r );
}

/* The records a drag from rec takes: the selection when rec is in it. */
PDRAGINFO wrp_wps_view_draginfo( HWND cnr, PMINIRECORDCORE rec )
{
    PMINIRECORDCORE r;
    BOOL            in_sel = FALSE;
    ULONG           n = 0, i = 0;
    PDRAGINFO       pdi;
    if( !rec ) return( NULL );
    for( r = next_selected( cnr, NULL ); r; r = next_selected( cnr, r ) ) {
        n++;
        if( r == rec ) in_sel = TRUE;
    }
    if( !in_sel ) n = 1;
    if( !( pdi = DrgAllocDraginfo( n ) ) ) return( NULL );
    for( r = in_sel ? next_selected( cnr, NULL ) : rec; r && i < n; r = in_sel ? next_selected( cnr, r ) : NULL ) {
        WPObject *obj = (WPObject *)OBJECT_FROM_PREC( r );
        DRAGITEM  it;
        memset( &it, 0, sizeof( it ) );
        it.hwndItem = cnr;
        if( obj && _wpFormatDragItem( obj, &it ) ) DrgSetDragitem( pdi, &it, sizeof( it ), i++ );
    }
    if( i == 0 ) { DrgFreeDraginfo( pdi ); return( NULL ); }
    pdi->cditem = (USHORT)i;
    return( pdi );
}

/* A record dragged out of a view: its objects (the selection with it),
 * formatted by wpFormatDragItem, dragged (DrgDrag waits for the drop). */
static void drag_record( HWND cnr, PMINIRECORDCORE rec )
{
    PDRAGINFO pdi = wrp_wps_view_draginfo( cnr, rec );
    DRAGIMAGE img;
    if( !pdi ) return;
    memset( &img, 0, sizeof( img ) );
    img.cb = sizeof( img );
    img.hImage = _wpQueryIcon( (WPObject *)OBJECT_FROM_PREC( rec ) );
    img.fl = DRG_ICON;
    DrgDrag( cnr, pdi, &img, 1, VK_ENDDRAG, NULL );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
}

/* Where a drop lands in a view's container: the drop point (desktop
 * coordinates) in the container's workspace. */
static void drop_point( HWND cnr, PDRAGINFO pdi, PPOINTL pt )
{
    pt->x = pdi->xDrop;
    pt->y = pdi->yDrop;
    WinMapWindowPoints( HWND_DESKTOP, cnr, pt, 1 );
}

/* CN_DRAGOVER / CN_DROP in a view: the record under the pointer's object,
 * else the folder, is asked (wpDragOver) and dropped on (wpDrop, item by
 * item, until one completes the drop or fails). The target frees the
 * DRAGINFO after a drop, not while it is dragged over (PM Reference,
 * DM_DROP). */
static MRESULT view_drag( WPFolder *folder, HWND cnr, USHORT code, PCNRDRAGINFO cdi )
{
    WPObject *target;
    PDRAGINFO pdi;
    MRESULT   mr = MRFROM2SHORT( DOR_NEVERDROP, 0 );
    if( !cdi || !( pdi = cdi->pDragInfo ) || !DrgAccessDraginfo( pdi ) ) return( mr );
    target = cdi->pRecord ? (WPObject *)OBJECT_FROM_PREC( (PMINIRECORDCORE)cdi->pRecord ) : (WPObject *)folder;
    if( !target ) return( mr );
    if( code == CN_DRAGOVER ) {
        mr = _wpDragOver( target, cnr, pdi );
    } else {
        USHORT i, n = (USHORT)DrgQueryDragitemCount( pdi );
        POINTL at;
        if( target == (WPObject *)folder ) {
            drop_point( cnr, pdi, &at );
            _wpSetNextIconPos( folder, &at );
        }
        for( i = 0; i < n; i++ ) {
            LONG rc = LONGFROMMR( _wpDrop( target, cnr, pdi, DrgQueryDragitemPtr( pdi, i ) ) );
            if( rc == RC_DROP_DROPCOMPLETE || rc == RC_DROP_ERROR ) break;
        }
        if( target == (WPObject *)folder ) _wpSetNextIconPos( folder, NULL );
        DrgFreeDraginfo( pdi );
        mr = 0;
    }
    return( mr );
}

/* The menu bar of a view (below, with the folder's menu methods). */
static void attach_menu_bar( HWND frame );
static BOOL selected_command( HWND frame, ULONG id );
static HWND desktop_view;
/* The strip at the top of the screen the desktop's view leaves to the
 * Task Bar (ADR-0192), set by the shell before the desktop opens. */
static ULONG desktop_top_inset;

void wrp_wps_set_desktop_inset( ULONG top )
{
    desktop_top_inset = top;
}

BOOL wrp_wps_is_desktop_view( HWND frame )
{
    return( frame && frame == desktop_view );
}

void wrp_wps_forget_view_folder( HWND frame )
{
    HWND client = WinWindowFromID( frame, FID_CLIENT );
    char cls[sizeof( FOLDER_VIEW_CLASS ) + 1];
    if( !client || !WinQueryClassName( client, sizeof( cls ), cls ) || strcmp( cls, FOLDER_VIEW_CLASS ) ) return;
    WinSetWindowPtr( client, QW_FOLDER, NULL );
}

static MRESULT folder_view_message( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2, WPFolder *folder );

/* A details column's drawing procedure (the Reference's FNOWNDRW). */
typedef BOOL ( EXPENTRY *OWNDRAWPROC )( HWND, PVOID, PVOID );

static MRESULT EXPENTRY folder_view_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPFolder *folder = (WPFolder *)WinQueryWindowPtr( hwnd, QW_FOLDER );
    ULONG     serial = 0;
    MRESULT   r;
    /* Its folder freed on another thread: nothing of it is asked (its
     * records' objects are their own, found by serial where it matters). */
    if( folder && wrp_wps_view_orphaned( hwnd ) ) folder = 0;
    /* Locked while the message is handled, so another thread's wpFree
     * waits for it; one freed or being freed meanwhile counts as gone
     * (ADR-0191 addendum 2026-12-13). */
    if( folder && msg != WM_DESTROY ) {
        serial = wrp_wps_serial( (WPObject *)folder );
        if( !serial || !wrp_wps_lock_serial( serial ) ) { folder = 0; serial = 0; }
    }
    r = folder_view_message( hwnd, msg, mp1, mp2, folder );
    if( serial ) wrp_wps_unlock_serial( serial );
    return( r );
}

static MRESULT folder_view_message( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2, WPFolder *folder )
{
    switch( msg ) {
    case WM_SIZE:
        /* The desktop's container has no border to show. */
        if( desktop_view && WinQueryWindow( hwnd, QW_PARENT ) == desktop_view )
            WinSetWindowPos( view_cnr( hwnd ), HWND_TOP, -1, -1, SHORT1FROMMP( mp2 ) + 2, SHORT2FROMMP( mp2 ) + 2,
                             SWP_MOVE | SWP_SIZE );
        else
            WinSetWindowPos( view_cnr( hwnd ), HWND_TOP, 0, 0, SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ), SWP_MOVE | SWP_SIZE );
        return( 0 );
    case WM_DRAWITEM: {
        /* A details cell of a column its class draws (CLASSFIELDINFO's
         * pfnOwnerDraw, the Reference's FNOWNDRW: the container, the
         * OWNERITEM, NULL as no comparison value is drawn); FALSE has the
         * container draw it. */
        POWNERITEM       oi = (POWNERITEM)mp2;
        PCNRDRAWITEMINFO di = oi ? (PCNRDRAWITEMINFO)(PVOID)(ULONG_PTR)oi->hItem : NULL;
        OWNDRAWPROC      draw;
        if( !oi || oi->hwnd != view_cnr( hwnd ) || !di || !di->pFieldInfo || !di->pRecord ) return( (MRESULT)FALSE );
        if( !( draw = (OWNDRAWPROC)(void ( * )( void ))di->pFieldInfo->pUserData ) ) return( (MRESULT)FALSE );
        return( MRFROMLONG( draw( oi->hwnd, oi, NULL ) != FALSE ) );
    }
    case WM_CONTROL:
        if( SHORT2FROMMP( mp1 ) == CN_ENTER ) {
            PNOTIFYRECORDENTER ne = (PNOTIFYRECORDENTER)mp2;
            if( ne && ne->pRecord ) _wpViewObject( (WPObject *)OBJECT_FROM_PREC( ne->pRecord ), ne->hwndCnr, OPEN_DEFAULT, 0 );
            return( 0 );
        }
        if( SHORT2FROMMP( mp1 ) == CN_EXPANDTREE ) {
            if( mp2 ) wrp_wps_tree_expanded( view_cnr( hwnd ), (PMINIRECORDCORE)mp2 );
            return( 0 );
        }
        if( SHORT2FROMMP( mp1 ) == CN_INITDRAG ) {
            PCNRDRAGINIT di = (PCNRDRAGINIT)mp2;
            if( di && di->pRecord ) drag_record( di->hwndCnr, (PMINIRECORDCORE)di->pRecord );
            return( 0 );
        }
        if( SHORT2FROMMP( mp1 ) == CN_DRAGOVER || SHORT2FROMMP( mp1 ) == CN_DROP ) {
            return( view_drag( folder, view_cnr( hwnd ), SHORT2FROMMP( mp1 ), (PCNRDRAGINFO)mp2 ) );
        }
        if( SHORT2FROMMP( mp1 ) == CN_CONTEXTMENU ) {
            PMINIRECORDCORE rec = (PMINIRECORDCORE)mp2;
            WPObject       *obj = rec ? (WPObject *)OBJECT_FROM_PREC( rec ) : (WPObject *)folder;
            POINTL          at;
            WinQueryPointerPos( HWND_DESKTOP, &at );
            WinMapWindowPoints( HWND_DESKTOP, hwnd, &at, 1 );
            /* Its serial, not the pointer: an object made later at the
             * address of one freed meanwhile is not it. */
            WinSetWindowULong( hwnd, QW_MENU_OBJ, obj ? ( wrp_wps_serial( obj ) ? wrp_wps_serial( obj ) : MENU_OBJ_UNKNOWN ) : 0 );
            /* The view's background: the folder's open-view menu. */
            if( obj ) _wpDisplayMenu( obj, hwnd, hwnd, &at, rec ? MENU_OBJECTPOPUP : MENU_OPENVIEWPOPUP, 0 );
            return( 0 );
        }
        break;
    case WM_COMMAND: {
        ULONG     serial = WinQueryWindowULong( hwnd, QW_MENU_OBJ );
        HWND      frame = WinQueryWindow( hwnd, QW_PARENT );
        ULONG     id = SHORT1FROMMP( mp1 );
        WPObject *obj;
        WinSetWindowULong( hwnd, QW_MENU_OBJ, 0 );
        /* The pop-up was modeless: its object may have gone since. Found
         * again by its serial, locked meanwhile (ADR-0191 rule 8). */
        if( serial ) {
            /* A pop-up's command goes to its object or nowhere: one whose
             * object is gone is dropped, never given to the folder (code
             * review 2026-12-12: its Delete moved the whole folder to the
             * Trash Bin). */
            if( serial != MENU_OBJ_UNKNOWN && ( obj = wrp_wps_lock_serial( serial ) ) != NULL ) {
                _wpMenuItemSelected( obj, frame, id );
                /* The command may have shown a box, during which the object
                 * may have been freed: given back only if it is still live. */
                wrp_wps_unlock_serial( serial );
            }
        }
        /* The menu bar's: the Selected pull-down's to the selected
         * objects, the others to the folder. */
        else if( id >= WRP_WPS_SELECTED_BASE && id < WRP_WPS_SELECTED_BASE + 0x100 ) selected_command( frame, id - WRP_WPS_SELECTED_BASE );
        else if( folder ) _wpMenuItemSelected( (WPObject *)folder, frame, id );
        return( 0 );
    }
    case WM_CLOSE: {
        HWND     frame = WinQueryWindow( hwnd, QW_PARENT );
        PUSEITEM u = NULL;
        if( folder && WinQueryWindowULong( hwnd, QW_VIEW ) == OPEN_CONTENTS ) store_icons( folder, view_cnr( hwnd ) );
        empty_view( folder, view_cnr( hwnd ) );
        while( folder && ( u = _wpFindUseItem( folder, USAGE_OPENVIEW, u ) ) != NULL ) {
            if( (HWND)( (PVIEWITEM)( u + 1 ) )->handle == frame ) {
                _wpDeleteFromObjUseList( folder, u );
                _wpFreeMem( folder, (PBYTE)u );
                break;
            }
        }
        /* The desktop's view gone: no handle of it kept. */
        if( frame == desktop_view ) desktop_view = NULLHANDLE;
        WinDestroyWindow( frame );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The most classes a details class is below WPObject, its own included;
 * the most details columns used. */
#define MAX_CLASS_DEPTH 16
#define MAX_DETAILS     32

/* The details columns: those of the folder's details class (its files',
 * WPFileSystem) and its parents (wpclsQueryDetailsInfo), copied into
 * copies and linked among themselves (round eight R6: the chain a class
 * gives runs through statics each wpclsQueryDetailsInfo relinks, so another
 * thread asking for another class's columns could change it under a walk;
 * libwps's classes link theirs under the details lock, held across the
 * query and the copy, so two of libwps's own walks, or a walk and a query
 * of libwps's classes, no longer meet; a program's class that links its
 * own columns after its parent returns does so outside the lock, as IBM's
 * sample does, and still can). Each
 * class's fields are placed after its parents' data in the records' details
 * data (after WRP_WPS_DETAILS_OFFSET), each column's offset there into
 * offsets. Their number, at most max (0: none, more data than a record
 * holds). */
static ULONG copy_fields( SOMClass *cls, PCLASSFIELDINFO copies, ULONG max, PULONG total )
{
    PCLASSFIELDINFO head = NULL, cf;
    ULONG           n, k;
    wrp_wps_details_lock();
    *total = 0;
    n = _wpclsQueryDetailsInfo( (M_WPObject *)cls, &head, total );
    for( k = 0, cf = head; k < n && k < max && cf; k++, cf = cf->pNextFieldInfo ) {
        copies[k] = *cf;
    }
    wrp_wps_details_unlock();
    /* At most max: the columns past it are left out, as before. */
    return( k );
}

static ULONG class_fields( SOMClass *cls, PCLASSFIELDINFO copies, PULONG offsets, ULONG max )
{
    SOMClass       *chain[MAX_CLASS_DEPTH], *c;
    ULONG           counts[MAX_CLASS_DEPTH], sizes[MAX_CLASS_DEPTH], total = 0, n, k;
    int             depth = 0, i;
    if( max > MAX_DETAILS ) max = MAX_DETAILS;
    /* The classes from the details class up to WPObject; then, from
     * WPObject down, how many columns and bytes each brings the total to. */
    for( c = cls; c && depth < MAX_CLASS_DEPTH; c = _somGetParent( c ) ) {
        chain[depth++] = c;
        if( c == _WPObject ) break;
    }
    if( !depth || chain[depth - 1] != _WPObject ) return( 0 );
    for( i = depth - 1; i >= 0; i-- ) {
        sizes[i] = 0;
        counts[i] = _wpclsQueryDetailsInfo( (M_WPObject *)chain[i], NULL, &sizes[i] );
    }
    n = copy_fields( cls, copies, max, &total );
    if( !n || total > WRP_WPS_DETAILS_MAX ) return( 0 );
    for( k = 0; k < n; k++ ) {
        /* The class this column is of: the first (from WPObject) whose
         * count passes it; its data starts after its parent's. */
        ULONG base = 0;
        for( i = depth - 1; i >= 0; i-- ) {
            if( k < counts[i] ) break;
            base = sizes[i];
        }
        offsets[k] = base + copies[k].offFieldData;
        copies[k].pNextFieldInfo = k + 1 < n ? &copies[k + 1] : NULL;
    }
    return( n );
}

/* The details view's columns: the details class's (wpSetFldrDetailsClass). */
static void details_columns( WPFolder *somSelf, HWND cnr )
{
    CLASSFIELDINFO  head[MAX_DETAILS];
    PCLASSFIELDINFO cf;
    PFIELDINFO      fi, f;
    FIELDINFOINSERT fii;
    ULONG           offsets[MAX_DETAILS], k;
    ULONG           n = class_fields( (SOMClass *)_wpQueryFldrDetailsClass( somSelf ), head, offsets, MAX_DETAILS );
    if( !n ) return;
    if( !( fi = (PFIELDINFO)WinSendMsg( cnr, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT( n ), 0 ) ) ) return;
    for( k = 0, cf = head, f = fi; k < n && cf && f; k++, cf = cf->pNextFieldInfo, f = f->pNextFieldInfo ) {
        f->flData = cf->flData;
        f->flTitle = cf->flTitle;
        f->pTitleData = cf->pTitleData;
        f->cxWidth = cf->cxWidth;
        f->offStruct = (ULONG)WRP_WPS_DETAILS_OFFSET + offsets[k];
        /* A column its class draws: the container asks the view
         * (WM_DRAWITEM), which calls the class's procedure, kept in the
         * column's user data. */
        if( cf->pfnOwnerDraw ) {
            f->flData |= CFA_OWNER;
            f->pUserData = (PVOID)cf->pfnOwnerDraw;
        }
    }
    memset( &fii, 0, sizeof( fii ) );
    fii.cb = sizeof( fii );
    fii.pFieldInfoOrder = (PFIELDINFO)CMA_END;
    fii.cFieldInfoInsert = (USHORT)n;
    fii.fInvalidateFieldInfo = TRUE;
    WinSendMsg( cnr, CM_INSERTDETAILFIELDINFO, MPFROMP( fi ), MPFROMP( &fii ) );
}

/* ---- Sorting (ADR-0144; round seven S6) ----
 * A folder sorts its icon and tree views by one sort and its details view
 * by another: each a field of the sort class's details that is not a
 * picture (its index among them: DEFAULTSORT=, 0 the title), or a
 * comparison function wpSetFldrSort gives. A field compares by its
 * CLASSFIELDINFO's pfnSort when it has one, else by its type; objects not
 * of the sort class come after those that are. The views are sorted as
 * they are filled, and keep the order while "always maintain"
 * (ALWAYSSORT=) is on.
 * TODO(unverified): DEFAULTSORT counting only these fields, the details
 * view's own sort and the tree view sharing the icon view's, pfnSort's
 * arguments (the two strings of a string field, else pointers to the two
 * values) and its result's sign, objects not of the sort class last, the
 * order of equal records (by title). */
#define FLDR_CLASS            "WPFolder"
#define FLDR_KEY_SORTFIELD    1
#define FLDR_KEY_ALWAYSSORT   2
#define FLDR_KEY_MENUBAR      3    /* before round eight S9: 1 shown, 0 not set */
#define FLDR_KEY_MENUBAR3     21   /* MENUBAR_ON / OFF / DEFAULT */
/* The instance's menuBar: 0, as SOM starts it, the system's setting. */
#define MENU_BAR_SYSTEM       0UL
#define MENU_BAR_SHOWN        1UL
#define MENU_BAR_HIDDEN       2UL
#define FLDR_KEY_SORTDETAILS  11
#define FLDR_KEY_SORTCLASS    12
#define FLDR_KEY_DETAILSCLASS 14
#define SORTABLE ( CFA_STRING | CFA_ULONG | CFA_DATE | CFA_TIME )
/* The sort classes whose fields are known at once. */
#define SORT_CLASSES_MAX      8

/* A field's own sort function (CLASSFIELDINFO.pfnSort): the two values,
 * as the Programming Reference's StringCompare takes two strings. */
typedef LONG ( EXPENTRY *FIELDSORT )( PVOID, PVOID );

typedef struct {
    PSZ       title;
    ULONG     offset;
    ULONG     type;
    FIELDSORT sort;
    FIELDSORT compare;   /* CLASSFIELDINFO.pfnCompare: the Include criteria's */
} SortField;

typedef struct {
    SOMClass *cls;
    ULONG     count;
    SortField field[WRP_WPS_SORT_FIELDS_MAX];
} SortTable;

static SortTable sort_tables[SORT_CLASSES_MAX];
static ULONG     sort_tables_known;

/* The sort fields of class cls (NULL: WPFileSystem), worked out once and
 * kept (a class's details info is the class's own, for its life); NULL
 * when the table is full or cls has no details. */
static const SortTable *sort_table_of( SOMClass *cls )
{
    CLASSFIELDINFO   head[MAX_DETAILS];
    PCLASSFIELDINFO  cf;
    ULONG            offsets[MAX_DETAILS], n, k, i;
    SortTable        found;
    const SortTable *t = NULL;
    if( !cls ) cls = _WPFileSystem;
    DosEnterCritSec();
    for( i = 0; i < sort_tables_known; i++ ) {
        if( sort_tables[i].cls == cls ) t = &sort_tables[i];
    }
    DosExitCritSec();
    if( t ) return( t );
    /* Worked out here, then published once in a critical section (several
     * threads may ask first). */
    memset( &found, 0, sizeof( found ) );
    found.cls = cls;
    n = class_fields( cls, head, offsets, MAX_DETAILS );
    for( k = 0, cf = head; k < n && cf && found.count < WRP_WPS_SORT_FIELDS_MAX; k++, cf = cf->pNextFieldInfo ) {
        SortField *f = &found.field[found.count];
        if( !( cf->flData & SORTABLE ) || ( cf->flData & CFA_BITMAPORICON ) ) continue;
        f->title = (PSZ)cf->pTitleData;
        f->offset = offsets[k];
        f->type = cf->flData & SORTABLE;
        f->sort = (FIELDSORT)(void ( * )( void ))cf->pfnSort;
        f->compare = (FIELDSORT)(void ( * )( void ))cf->pfnCompare;
        found.count++;
    }
    if( !found.count ) return( NULL );
    DosEnterCritSec();
    for( i = 0; i < sort_tables_known && sort_tables[i].cls != cls; i++ ) {}
    if( i == sort_tables_known && i < SORT_CLASSES_MAX ) {
        sort_tables[i] = found;
        sort_tables_known++;
    }
    t = i < sort_tables_known ? &sort_tables[i] : NULL;
    DosExitCritSec();
    return( t );
}

static const SortTable *folder_sort_table( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    return( sort_table_of( (SOMClass *)_sortClass ) );
}

ULONG wrp_wps_sort_fields( void *folder, PSZ *titles, PULONG offsets, ULONG max )
{
    const SortTable *t = folder_sort_table( (WPFolder *)folder );
    ULONG            i;
    for( i = 0; t && i < t->count && i < max; i++ ) {
        if( titles ) titles[i] = t->field[i].title;
        if( offsets ) offsets[i] = t->field[i].offset;
    }
    return( i );
}

static int compare_text( const char *x, const char *y )
{
    x = x ? x : "";
    y = y ? y : "";
    for( ;; x++, y++ ) {
        char cx = *x, cy = *y;
        if( cx >= 'a' && cx <= 'z' ) cx = (char)( cx - 32 );
        if( cy >= 'a' && cy <= 'z' ) cy = (char)( cy - 32 );
        if( cx != cy || !cx ) return( (unsigned char)cx - (unsigned char)cy );
    }
}

static int compare_ulong( ULONG a, ULONG b ) { return( a < b ? -1 : a > b ); }

static int compare_typed( ULONG type, PBYTE x, PBYTE y );

/* Two values of field f, at x and y in two records' details data. */
static int compare_field( const SortField *f, PBYTE x, PBYTE y )
{
    if( f->sort ) {
        LONG r = f->type == CFA_STRING ? f->sort( *(PSZ *)x, *(PSZ *)y ) : f->sort( x, y );
        return( r < 0 ? -1 : r > 0 );
    }
    return( compare_typed( f->type, x, y ) );
}

/* Two values of a field of type `type` (CFA_STRING: two PSZs). */
static int compare_typed( ULONG type, PBYTE x, PBYTE y )
{
    switch( type ) {
    case CFA_STRING: return( compare_text( *(PSZ *)x, *(PSZ *)y ) );
    case CFA_ULONG:  return( compare_ulong( *(PULONG)x, *(PULONG)y ) );
    case CFA_DATE: {
        PCDATE p = (PCDATE)x, q = (PCDATE)y;
        return( compare_ulong( ( (ULONG)p->year << 16 ) | ( (ULONG)p->month << 8 ) | p->day,
                               ( (ULONG)q->year << 16 ) | ( (ULONG)q->month << 8 ) | q->day ) );
    }
    case CFA_TIME: {
        PCTIME p = (PCTIME)x, q = (PCTIME)y;
        return( compare_ulong( ( (ULONG)p->hours << 16 ) | ( (ULONG)p->minutes << 8 ) | p->seconds,
                               ( (ULONG)q->hours << 16 ) | ( (ULONG)q->minutes << 8 ) | q->seconds ) );
    }
    }
    return( 0 );
}

/* The details data of obj into `details` (WRP_WPS_DETAILS_MAX bytes,
 * zeros past it); FALSE when its class's data does not fit. Read from
 * the object, not a record: a details view of another class keeps only
 * WPObject's part in its records (wpobject.c's fill_details). */
static BOOL object_details( WPObject *obj, PBYTE details )
{
    ULONG size = 0, cb = 0;
    PVOID at = details;
    memset( details, 0, WRP_WPS_DETAILS_MAX );
    _wpclsQueryDetailsInfo( (M_WPObject *)_somGetClass( obj ), NULL, &size );
    if( size > WRP_WPS_DETAILS_MAX ) return( FALSE );
    _wpQueryDetailsData( obj, &at, &cb );
    return( TRUE );
}

/* A container's sort procedure (wpSetFldrSort's pfnCompare is one). */
typedef SHORT ( EXPENTRY *SORTPROC )( PMINIRECORDCORE, PMINIRECORDCORE, PVOID );

/* Two records of a folder's view in the view's sort order: its comparison
 * function, else its field (objects of the sort class first), then the
 * title. */
static SHORT by_view_sort( PMINIRECORDCORE a, PMINIRECORDCORE b, PVOID storage, BOOL details )
{
    WPObject *x = a ? (WPObject *)OBJECT_FROM_PREC( a ) : NULL;
    WPObject *y = b ? (WPObject *)OBJECT_FROM_PREC( b ) : NULL;
    WPFolder *folder = x ? _wpQueryFolder( x ) : NULL;
    int       r = 0;
    if( folder && y ) {
        WPFolderData    *somThis = WPFolderGetData( folder );
        PFNCOMPARE       own = details ? _sortCompareDetails : _sortCompare;
        ULONG            index = details ? _sortFieldDetails : _sortField;
        const SortTable *t;
        if( own ) return( ( (SORTPROC)(void ( * )( void ))own )( a, b, storage ) );
        if( index && ( t = sort_table_of( (SOMClass *)_sortClass ) ) != NULL && index < t->count ) {
            BOOL in_x = _somIsA( x, t->cls ), in_y = _somIsA( y, t->cls );
            BYTE dx[WRP_WPS_DETAILS_MAX], dy[WRP_WPS_DETAILS_MAX];
            if( in_x && in_y && object_details( x, dx ) && object_details( y, dy ) )
                r = compare_field( &t->field[index], dx + t->field[index].offset, dy + t->field[index].offset );
            else if( in_x && in_y )
                r = 0;
            else
                r = (int)in_y - (int)in_x;
        }
    }
    if( !r ) r = compare_text( a ? a->pszIcon : NULL, b ? b->pszIcon : NULL );
    return( (SHORT)( r < 0 ? -1 : r > 0 ) );
}

static SHORT EXPENTRY by_sort( PMINIRECORDCORE a, PMINIRECORDCORE b, PVOID storage )
{
    return( by_view_sort( a, b, storage, FALSE ) );
}

static SHORT EXPENTRY by_details_sort( PMINIRECORDCORE a, PMINIRECORDCORE b, PVOID storage )
{
    return( by_view_sort( a, b, storage, TRUE ) );
}

/* The folder's sort for a view put on its container, and the records
 * sorted. */
static void sort_view( WPFolder *somSelf, HWND cnr, ULONG view )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    SORTPROC      proc = view == OPEN_DETAILS ? by_details_sort : by_sort;
    CNRINFO       ci;
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.pSortRecord = _alwaysSort ? (PVOID)proc : NULL;
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_PSORTRECORD ) );
    WinSendMsg( cnr, CM_SORTRECORD, MPFROMP( proc ), 0 );
}

static void sort_views( WPFolder *somSelf )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( v->hwndCnr ) sort_view( somSelf, v->hwndCnr, v->view );
    }
}

/* The view of the folder that container cnr shows (OPEN_CONTENTS when it
 * is none of them). */
static ULONG view_of_cnr( WPFolder *somSelf, HWND cnr )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( v->hwndCnr == cnr ) return( v->view );
    }
    return( OPEN_CONTENTS );
}

/* The icon views' sort field (the Sort page's) and whether it is kept. */
void wrp_wps_folder_sort( void *folder, PULONG index, PBOOL always )
{
    WPFolderData *somThis = WPFolderGetData( (WPFolder *)folder );
    if( index ) *index = _sortField;
    if( always ) *always = _alwaysSort;
}

/* A sort of views (OPEN_CONTENTS, OPEN_DETAILS, 0 both) by field index
 * of the sort class's, applied and saved. */
static BOOL set_sort( WPFolder *somSelf, ULONG views, ULONG index, BOOL always )
{
    WPFolderData    *somThis = WPFolderGetData( somSelf );
    const SortTable *t = folder_sort_table( somSelf );
    if( !t || index >= t->count ) return( FALSE );
    if( views != OPEN_DETAILS ) {
        _sortField = index;
        _sortCompare = NULL;
    }
    if( views != OPEN_CONTENTS ) {
        _sortFieldDetails = index;
        _sortCompareDetails = NULL;
    }
    _alwaysSort = always != FALSE;
    sort_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

/* The Sort page's, DEFAULTSORT='s and ALWAYSSORT='s: every view. */
BOOL wrp_wps_set_folder_sort( void *folder, ULONG index, BOOL always )
{
    return( set_sort( (WPFolder *)folder, 0, index, always ) );
}

SOM_Scope PVOID SOMLINK wpfo_wpQueryFldrSort( WPFolder *somSelf, ULONG ulView, ULONG ulType )
{
    WPFolderData    *somThis = WPFolderGetData( somSelf );
    PSORTFASTINFO    info = (PSORTFASTINFO)_sortInfo;
    BOOL             details = ulView == OPEN_DETAILS;
    ULONG            index = details ? _sortFieldDetails : _sortField;
    const SortTable *t = folder_sort_table( somSelf );
    (void)ulType;
    /* One SORTFASTINFO a view, kept with the folder. */
    if( !info && !( info = (PSORTFASTINFO)SOMMalloc( 2 * sizeof( SORTFASTINFO ) ) ) ) return( NULL );
    _sortInfo = info;
    info += details;
    info->pfnCompare = details ? _sortCompareDetails : _sortCompare;
    info->FieldOffset = t && index < t->count ? t->field[index].offset : 0;
    info->Class = _sortClass ? (M_WPObject *)_sortClass : _WPFileSystem;
    return( info );
}

/* A comparison function, else the sort class's field at FieldOffset
 * (FALSE when no sortable field is there), for ulView (0 both); NULL the
 * title. */
SOM_Scope BOOL SOMLINK wpfo_wpSetFldrSort( WPFolder *somSelf, PVOID pSortRecord, ULONG ulView, ULONG ulType )
{
    WPFolderData    *somThis = WPFolderGetData( somSelf );
    PSORTFASTINFO    info = (PSORTFASTINFO)pSortRecord;
    const SortTable *t;
    ULONG            i;
    (void)ulType;
    if( ulView != 0 && ulView != OPEN_CONTENTS && ulView != OPEN_DETAILS ) return( FALSE );
    if( !info ) return( set_sort( somSelf, ulView, 0, _alwaysSort ) );
    if( info->pfnCompare ) {
        if( ulView != OPEN_DETAILS ) _sortCompare = info->pfnCompare;
        if( ulView != OPEN_CONTENTS ) _sortCompareDetails = info->pfnCompare;
        sort_views( somSelf );
        return( TRUE );
    }
    if( !( t = folder_sort_table( somSelf ) ) ) return( FALSE );
    for( i = 0; i < t->count && t->field[i].offset != info->FieldOffset; i++ ) {}
    return( i < t->count && set_sort( somSelf, ulView, i, _alwaysSort ) );
}

/* The index in table `to` of field `index` of table `from` (by its
 * title); 0 when it has none. */
static ULONG same_field( const SortTable *from, ULONG index, const SortTable *to )
{
    ULONG i;
    if( !from || index >= from->count || !from->field[index].title ) return( 0 );
    for( i = 0; i < to->count; i++ ) {
        if( to->field[i].title && strcmp( to->field[i].title, from->field[index].title ) == 0 ) return( i );
    }
    return( 0 );
}

SOM_Scope M_WPObject *SOMLINK wpfo_wpQueryFldrSortClass( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    return( _sortClass ? (M_WPObject *)_sortClass : _WPFileSystem );
}

SOM_Scope BOOL SOMLINK wpfo_wpSetFldrSortClass( WPFolder *somSelf, M_WPObject *Class )
{
    WPFolderData    *somThis = WPFolderGetData( somSelf );
    const SortTable *t, *old = folder_sort_table( somSelf );
    if( !Class || !_somDescendedFrom( (SOMClass *)Class, _WPObject ) || !( t = sort_table_of( (SOMClass *)Class ) ) )
        return( FALSE );
    _sortClass = (SOMClass *)Class == _WPFileSystem ? NULL : (PVOID)Class;
    /* Each view's field kept by its title when the new class has it, else
     * by the title. */
    _sortField = same_field( old, _sortField, t );
    _sortFieldDetails = same_field( old, _sortFieldDetails, t );
    sort_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

static void fill_view( WPFolder *somSelf, HWND cnr, ULONG view );

/* ---- The details class (round eight S2; the Reference's
 * wpQueryFldrDetailsClass / wpSetFldrDetailsClass and DETAILSCLASS=) ---- */

SOM_Scope M_WPObject *SOMLINK wpfo_wpQueryFldrDetailsClass( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    return( _detailsClass ? (M_WPObject *)_detailsClass : _WPFileSystem );
}

/* A class below WPObject: the open details views get its columns, their
 * records its data. */
SOM_Scope BOOL SOMLINK wpfo_wpSetFldrDetailsClass( WPFolder *somSelf, M_WPObject *Class )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    PUSEITEM      u = NULL;
    if( !Class || !_somDescendedFrom( (SOMClass *)Class, _WPObject ) ) return( FALSE );
    _detailsClass = (SOMClass *)Class == _WPFileSystem ? NULL : (PVOID)Class;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( v->view != OPEN_DETAILS || !v->hwndCnr ) continue;
        empty_view( somSelf, v->hwndCnr );
        WinSendMsg( v->hwndCnr, CM_REMOVEDETAILFIELDINFO, 0, MPFROM2SHORT( 0, CMA_FREE | CMA_INVALIDATE ) );
        details_columns( somSelf, v->hwndCnr );
        fill_view( somSelf, v->hwndCnr, v->view );
    }
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

/* The details class of the folder whose details view cnr is, else NULL
 * (wpobject.c's records: an object not of it keeps WPObject's data only). */
SOMClass *wrp_wps_details_class_of( HWND cnr )
{
    HWND      client = cnr ? WinQueryWindow( cnr, QW_PARENT ) : NULLHANDLE;
    WPFolder *folder;
    char      cls[32];
    if( !client || !WinQueryClassName( client, sizeof( cls ), cls ) || strcmp( cls, FOLDER_VIEW_CLASS ) != 0 ) return( NULL );
    if( WinQueryWindowULong( client, QW_VIEW ) != OPEN_DETAILS ) return( NULL );
    if( !( folder = (WPFolder *)WinQueryWindowPtr( client, QW_FOLDER ) ) ) return( NULL );
    return( (SOMClass *)_wpQueryFldrDetailsClass( folder ) );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderSortPage( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_SORT ) );
}

/* WPObject's pages (through WPFileSystem's), then above them View,
 * Include, Sort and Background (each inserted first). */
SOM_Scope BOOL SOMLINK wpfo_wpAddSettingsPages( WPFolder *somSelf, HWND hwndNotebook )
{
    BOOL ok = WPFolder_parent_WPFileSystem_wpAddSettingsPages( somSelf, hwndNotebook );
    ok = _wpAddFolderMenu2Page( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFolderBackgroundPage( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFolderSortPage( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFolderIncludePage( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFolderView3Page( somSelf, hwndNotebook ) != 0 && ok;
    ok = _wpAddFolderView2Page( somSelf, hwndNotebook ) != 0 && ok;
    return( _wpAddFolderView1Page( somSelf, hwndNotebook ) != 0 && ok );
}

static void look_setup( WPFolder *somSelf, PSZ setup );

/* ALWAYSSORT=YES|NO and DEFAULTSORT=index, after WPFileSystem's keys;
 * ICONVIEW= and BACKGROUND= (look_setup). */
SOM_Scope BOOL SOMLINK wpfo_wpSetup( WPFolder *somSelf, PSZ pszSetupString )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    char          value[16];
    ULONG         cb, index = _sortField;
    BOOL          always = _alwaysSort;
    if( !WPFolder_parent_WPFileSystem_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( !pszSetupString ) return( TRUE );
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, pszSetupString, "ALWAYSSORT", value, &cb ) ) {
        if( !stricmp( value, "YES" ) ) always = TRUE;
        else if( !stricmp( value, "NO" ) ) always = FALSE;
    }
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, pszSetupString, "DEFAULTSORT", value, &cb ) && value[0] >= '0' && value[0] <= '9' ) {
        index = (ULONG)atol( value );
    }
    if( index != _sortField || always != _alwaysSort ) wrp_wps_set_folder_sort( somSelf, index, always );
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, pszSetupString, "MENUBAR", value, &cb ) ) {
        if( !stricmp( value, "YES" ) ) _wpSetMenuBarVisibility( somSelf, MENUBAR_ON );
        else if( !stricmp( value, "NO" ) ) _wpSetMenuBarVisibility( somSelf, MENUBAR_OFF );
    }
    {
        char      name[WP_MAX_TITLE];
        SOMClass *cls;
        cb = sizeof( name );
        if( _wpScanSetupString( somSelf, pszSetupString, "DETAILSCLASS", name, &cb ) && ( cls = wrp_wps_find_class( name ) ) != NULL )
            _wpSetFldrDetailsClass( somSelf, (M_WPObject *)cls );
    }
    look_setup( somSelf, pszSetupString );
    return( TRUE );
}

static BOOL save_look( WPFolder *somSelf );
static void restore_look( WPFolder *somSelf );

SOM_Scope BOOL SOMLINK wpfo_wpSaveState( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    return( WPFolder_parent_WPFileSystem_wpSaveState( somSelf )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_SORTFIELD, _sortField )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_SORTDETAILS, _sortFieldDetails )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_SORTCLASS,
                              _sortClass ? _somGetName( (SOMClass *)_sortClass ) : "" )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_DETAILSCLASS,
                              _detailsClass ? _somGetName( (SOMClass *)_detailsClass ) : "" )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_ALWAYSSORT, _alwaysSort )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_MENUBAR, _menuBar == MENU_BAR_SHOWN )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_MENUBAR3, wrp_wps_folder_menu_bar_setting( somSelf ) )
            && save_look( somSelf ) );
}

SOM_Scope BOOL SOMLINK wpfo_wpRestoreState( WPFolder *somSelf, ULONG ulReserved )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    ULONG            v, cb;
    char             name[WP_MAX_TITLE];
    const SortTable *t;
    if( !WPFolder_parent_WPFileSystem_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    /* The sort class by its name: a class known now, below WPObject, with
     * fields to sort by; else WPFileSystem. */
    cb = sizeof( name );
    if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_SORTCLASS, name, &cb ) ) {
        SOMClass *cls;
        _sortClass = NULL;
        if( !cb || cb > sizeof( name ) ) cb = 1;
        name[cb - 1] = '\0';
        cls = name[0] ? wrp_wps_find_class( name ) : NULL;
        if( cls && _somDescendedFrom( cls, _WPObject ) && cls != _WPFileSystem && sort_table_of( cls ) ) _sortClass = cls;
    }
    /* The details class the same way, any class below WPObject. */
    cb = sizeof( name );
    if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_DETAILSCLASS, name, &cb ) ) {
        SOMClass *cls;
        _detailsClass = NULL;
        if( !cb || cb > sizeof( name ) ) cb = 1;
        name[cb - 1] = '\0';
        cls = name[0] ? wrp_wps_find_class( name ) : NULL;
        if( cls && _somDescendedFrom( cls, _WPObject ) && cls != _WPFileSystem ) _detailsClass = cls;
    }
    t = folder_sort_table( somSelf );
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_SORTFIELD, &v ) && t && v < t->count ) _sortField = v;
    /* A state saved before the details view had its own: the icon views'. */
    _sortFieldDetails = _sortField;
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_SORTDETAILS, &v ) && t && v < t->count ) _sortFieldDetails = v;
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_ALWAYSSORT, &v ) ) _alwaysSort = v != 0;
    /* Saved as MENUBAR_ON / OFF / DEFAULT under its own key. A state saved
     * before round eight S9 holds only the old key, 1 or 0, and every
     * folder never set saved 0 then: 0 follows the system-wide setting, or
     * no folder saved before would (code review 2026-12-16). */
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_MENUBAR3, &v ) )
        _menuBar = v == MENUBAR_ON ? MENU_BAR_SHOWN : v == MENUBAR_DEFAULT ? MENU_BAR_SYSTEM : MENU_BAR_HIDDEN;
    else if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_MENUBAR, &v ) )
        _menuBar = v ? MENU_BAR_SHOWN : MENU_BAR_SYSTEM;
    restore_look( somSelf );
    return( TRUE );
}

static void store_icons( WPFolder *somSelf, HWND cnr );
static BOOL icon_layout( HWND cnr );
static BOOL included( WPFolder *somSelf, WPObject *obj );
static ULONG view_attr( WPFolder *somSelf, ULONG ulView );
static void view_font_and_size( WPFolder *somSelf, HWND cnr, ULONG ulView );
static void dress_view( WPFolder *somSelf, HWND cnr, BOOL desktop, ULONG ulView );

/* The height of a desktop icon's cell (the icon and a line of its title),
 * which a moved icon keeps clear of the view's top (Warpine's own,
 * unverified). */
#define DESKTOP_ICON_CELL_H 48

/* The icon view's records moved to their saved positions (.ICONPOS), or
 * to where their ICONPOS= setup put them (percent of the view). On the
 * desktop, an icon saved before the Task Bar took its strip at the top
 * (round five S2, ADR-0192 addendum) is moved down into the view, once:
 * the positions are stored again. */
static void place_icons( WPFolder *somSelf, HWND cnr )
{
    PMINIRECORDCORE rec;
    RECTL           r;
    char            id[CCHMAXSTRING];
    BOOL            desktop = wrp_wps_is_desktop_view( WinQueryWindow( WinQueryWindow( cnr, QW_PARENT ), QW_PARENT ) );
    BOOL            moved = FALSE;
    /* Positions mean something in the non-grid format only. */
    if( !icon_layout( cnr ) ) return;
    _wpInitIconPosData( somSelf );
    WinQueryWindowRect( cnr, &r );
    for( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
         rec && rec != (PMINIRECORDCORE)-1;
         rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        WPObject *obj = (WPObject *)OBJECT_FROM_PREC( rec );
        POINTL    at;
        LONG      px, py;
        BOOL      saved = FALSE;
        if( obj && _wpIdentify( obj, id ) && _wpQueryIconPosition( somSelf, id, &at, NULL ) ) {
            rec->ptlIcon = at;
            saved = TRUE;
        } else if( obj && wrp_wps_initial_icon_pos( obj, &px, &py ) ) {
            rec->ptlIcon.x = ( r.xRight - r.xLeft ) * px / 100;
            rec->ptlIcon.y = ( r.yTop - r.yBottom ) * py / 100;
        }
        /* Only a saved position: the container places the others itself. */
        if( desktop && saved && rec->ptlIcon.y + DESKTOP_ICON_CELL_H > r.yTop - r.yBottom ) {
            rec->ptlIcon.y = r.yTop - r.yBottom - DESKTOP_ICON_CELL_H;
            if( rec->ptlIcon.y < 0 ) rec->ptlIcon.y = 0;
            moved = TRUE;
        }
    }
    _wpFreeIconPosData( somSelf );
    if( moved ) store_icons( somSelf, cnr );
    WinInvalidateRect( cnr, NULL, TRUE );
}

/* Every record's position in the icon view stored (.ICONPOS). */
static void store_icons( WPFolder *somSelf, HWND cnr )
{
    PMINIRECORDCORE rec;
    char            id[CCHMAXSTRING];
    ULONG           size = 0, at = 0;
    PBYTE           block;
    int             pass;
    if( !icon_layout( cnr ) ) return;
    /* Two passes: the size, then the entries. */
    for( pass = 0; pass < 2; pass++ ) {
        if( pass == 1 && ( !size || !( block = (PBYTE)SOMMalloc( size ) ) ) ) return;
        for( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
             rec && rec != (PMINIRECORDCORE)-1;
             rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
            WPObject *obj = (WPObject *)OBJECT_FROM_PREC( rec );
            if( !obj || !_wpIdentify( obj, id ) ) continue;
            if( pass == 0 ) { size += ICONPOS_ENTRY( id ); continue; }
            if( at + ICONPOS_ENTRY( id ) > size ) break;
            memcpy( block + at, &rec->ptlIcon, sizeof( POINTL ) );
            strcpy( (char *)block + at + sizeof( POINTL ), id );
            at += ICONPOS_ENTRY( id );
        }
    }
    _wpStoreIconPosData( somSelf, (PICONPOS)block, at );
    SOMFree( block );
}


/* A tree record's folders as its children, unless it has some already. */
void wrp_wps_tree_children( HWND cnr, PMINIRECORDCORE rec )
{
    WPObject *obj = (WPObject *)OBJECT_FROM_PREC( rec ), *sub;
    PMINIRECORDCORE child = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ),
                                                         MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) );
    if( !obj || !_somIsA( obj, _WPFolder ) || ( child && child != (PMINIRECORDCORE)-1 ) ) return;
    _wpPopulate( (WPFolder *)obj, 0, NULL, TRUE );
    for( sub = _wpQueryContent( (WPFolder *)obj, NULL, QC_FIRST ); sub; sub = _wpQueryContent( (WPFolder *)obj, sub, QC_NEXT ) ) {
        if( _somIsA( sub, _WPFolder ) ) _wpCnrInsertObject( sub, cnr, NULL, rec, NULL );
    }
}

/* A tree record expanded: its children's folders come in, so that each of
 * them shows whether it can be expanded in turn (the tree fills in as it is
 * opened, one level ahead of what is shown). */
void wrp_wps_tree_expanded( HWND cnr, PMINIRECORDCORE rec )
{
    PMINIRECORDCORE child = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ),
                                                         MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) );
    while( child && child != (PMINIRECORDCORE)-1 ) {
        wrp_wps_tree_children( cnr, child );
        child = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( child ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) );
    }
}

/* The records of the folder's content (folders only in the tree view, each
 * with its own folders under it; deeper levels come as it is expanded). */
static void fill_view( WPFolder *somSelf, HWND cnr, ULONG view )
{
    BOOL      tree = view == OPEN_TREE;
    WPObject *obj;
    _wpPopulate( somSelf, 0, NULL, tree );
    for( obj = _wpQueryContent( somSelf, NULL, QC_FIRST ); obj; obj = _wpQueryContent( somSelf, obj, QC_NEXT ) ) {
        PMINIRECORDCORE rec;
        if( tree && !_somIsA( obj, _WPFolder ) ) continue;
        if( !tree && !included( somSelf, obj ) ) continue;
        rec = _wpCnrInsertObject( obj, cnr, NULL, NULL, NULL );
        if( tree && rec ) wrp_wps_tree_children( cnr, rec );
    }
    sort_view( somSelf, cnr, view );
    if( view == OPEN_CONTENTS ) {
        WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 );
        place_icons( somSelf, cnr );
    }
}

SOM_Scope HWND SOMLINK wpfo_wpOpen( WPFolder *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_CONTENTS && ulView != OPEN_TREE && ulView != OPEN_DETAILS )
        return( WPFolder_parent_WPFileSystem_wpOpen( somSelf, hwndCnr, ulView, param ) );
    /* The session's desktop opens as the screen's background (ADR-0190):
     * its icon view without chrome over the whole screen, kept below every
     * other frame; only the Workplace Shell may open it so, and anywhere
     * else it opens as a folder. */
    if( ulView == OPEN_CONTENTS && wrp_wps_is_session_desktop( (WPObject *)somSelf ) ) {
        HWND frame = wrp_wps_open_folder_view( somSelf, OPEN_CONTENTS, TRUE );
        if( frame ) return( frame );
    }
    return( wrp_wps_open_folder_view( somSelf, ulView, FALSE ) );
}

/* desktop_view: the session's desktop view, once open (ADR-0190), a
 * frame without chrome over the whole screen, kept below every other
 * frame. */

/* Open folder view ulView (OPEN_CONTENTS, OPEN_TREE or OPEN_DETAILS) of
 * `folder`: a standard frame, or with `desktop` the desktop's icon view,
 * which only the Workplace Shell may open:
 * NULLHANDLE when WrpSetDesktopWindow refuses it. */
HWND wrp_wps_open_folder_view( void *folder, ULONG ulView, BOOL desktop )
{
    WPFolder *somSelf = (WPFolder *)folder;
    ULONG     fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MAXBUTTON | FCF_SHELLPOSITION | FCF_TASKLIST;
    ULONG     attr, bg = SYSCLR_BACKGROUND;
    HWND      frame, client, cnr;
    RECTL     r;
    CNRINFO   ci;
    PUSEITEM  u;
    PVIEWITEM v;
    PSZ       name;
    if( desktop ) {
        if( desktop_view && WinIsWindow( WinQueryAnchorBlock( HWND_DESKTOP ), desktop_view ) ) {
            WinSetWindowPos( desktop_view, NULLHANDLE, 0, 0, 0, 0, SWP_SHOW | SWP_ACTIVATE );
            return( desktop_view );
        }
        fl = 0;
        ulView = OPEN_CONTENTS;
    } else {
        fl |= wrp_wps_view_buttons( somSelf );
    }
    switch( ulView ) {
    case OPEN_CONTENTS: name = desktop ? "Desktop" : "Icon View"; break;
    case OPEN_TREE:     name = "Tree View"; break;
    case OPEN_DETAILS:  name = "Details View"; break;
    default:            return( NULLHANDLE );
    }
    attr = view_attr( somSelf, ulView );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), FOLDER_VIEW_CLASS, folder_view_proc, CS_SIZEREDRAW,
                      FOLDER_VIEW_WORDS );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, FOLDER_VIEW_CLASS, "", 0, NULLHANDLE, 0, &client );
    if( !frame ) return( NULLHANDLE );
    if( desktop ) {
        if( WrpSetDesktopWindow( frame ) != NO_ERROR ) {
            WinDestroyWindow( frame );
            return( NULLHANDLE );
        }
        desktop_view = frame;
        /* Below the Task Bar's strip, so that its icons are laid out
         * where they show. */
        WinSetWindowPos( frame, HWND_BOTTOM, 0, 0, WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ),
                         WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) - (LONG)desktop_top_inset,
                         SWP_MOVE | SWP_SIZE | SWP_ZORDER );
    }
    WinSetWindowPtr( client, QW_FOLDER, somSelf );
    WinSetWindowULong( client, QW_VIEW, ulView );
    WinQueryWindowRect( client, &r );
    cnr = WinCreateWindow( client, WC_CONTAINER, "", WS_VISIBLE | CCS_MINIRECORDCORE | CCS_EXTENDSEL,
                           0, 0, r.xRight, r.yTop, client, HWND_TOP, FOLDER_CNR_ID, NULL, NULL );
    u = (PUSEITEM)_wpAllocMem( somSelf, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
    if( !cnr || !u ) {
        if( u ) _wpFreeMem( somSelf, (PBYTE)u );
        WinDestroyWindow( frame );
        return( NULLHANDLE );
    }
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = attr;
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    /* The desktop's colour, past its border (folder_view_proc's WM_SIZE). */
    if( desktop ) {
        WinSetPresParam( cnr, PP_BACKGROUNDCOLORINDEX, sizeof( bg ), &bg );
        WinSetWindowPos( cnr, HWND_TOP, -1, -1, r.xRight + 2, r.yTop + 2, SWP_MOVE | SWP_SIZE );
    }
    /* A view in the folder's background (round seven S5; every view since
     * round eight S5). */
    dress_view( somSelf, cnr, desktop, ulView );
    if( ulView == OPEN_DETAILS ) details_columns( somSelf, cnr );
    view_font_and_size( somSelf, cnr, ulView );
    fill_view( somSelf, cnr, ulView );
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = ulView;
    v->handle = frame;
    v->hwndCnr = cnr;
    _wpAddToObjUseList( somSelf, u );
    if( !desktop && _wpQueryMenuBarVisibility( somSelf ) == MENUBAR_ON ) attach_menu_bar( frame );
    _wpRegisterView( somSelf, frame, name );
    if( !desktop ) wrp_wps_view_frame( somSelf, frame );
    WinShowWindow( frame, TRUE );
    return( frame );
}

/* The container of `frame`'s folder view, or of the folder's first open
 * view without one. */
static HWND menu_cnr( WPFolder *somSelf, HWND frame )
{
    PUSEITEM u = NULL;
    if( frame ) return( view_cnr( WinWindowFromID( frame, FID_CLIENT ) ) );
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( v->hwndCnr ) return( v->hwndCnr );
    }
    return( NULLHANDLE );
}

/* Every open view of the folder filled again from the directory: new
 * entries come in (TODO(unverified): entries gone stay until their objects
 * go). */
static void refresh_views( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    PUSEITEM      u = NULL;
    DosEnterCritSec();
    _flags = 0;
    DosExitCritSec();
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( !v->hwndCnr ) continue;
        empty_view( somSelf, v->hwndCnr );
        fill_view( somSelf, v->hwndCnr, v->view );
    }
    if( !_flags ) _wpPopulate( somSelf, 0, NULL, FALSE );
}

/* A folder's open-view items (wpDisplayMenu's MENU_OPENVIEWPOPUP); the
 * rest are WPObject's. `hwndFrame` is the view's frame (NULLHANDLE: the
 * folder's first open view). */
/* ---- The menu bar (MENUBAR=, wpSetMenuBarVisibility) ---- */

/* The system-wide setting (round eight S9): the user profile's
 * WrpWPS:Folders MenuBar, "1" for menu bars; off when unset, Warp 3's
 * views (unverified: Warp 4 set it on its own page). */
#define FOLDERS_APP      "WrpWPS:Folders"
#define FOLDERS_MENU_BAR "MenuBar"

BOOL wrp_wps_folder_menu_bars( void )
{
    return( PrfQueryProfileInt( HINI_USERPROFILE, FOLDERS_APP, FOLDERS_MENU_BAR, 0 ) != 0 );
}

BOOL wrp_wps_set_folder_menu_bars( BOOL on )
{
    return( PrfWriteProfileString( HINI_USERPROFILE, FOLDERS_APP, FOLDERS_MENU_BAR, on ? "1" : "0" ) );
}

/* The folder's own setting: MENUBAR_ON, MENUBAR_OFF, or MENUBAR_DEFAULT
 * (the system's; a folder never set has it). */
ULONG wrp_wps_folder_menu_bar_setting( WPFolder *somSelf )
{
    ULONG v = WPFolderGetData( somSelf )->menuBar;
    return( v == MENU_BAR_SHOWN ? MENUBAR_ON : v == MENU_BAR_HIDDEN ? MENUBAR_OFF : MENUBAR_DEFAULT );
}

/* MENUBAR_ON or MENUBAR_OFF, as the Reference gives it: the folder's
 * own setting, or the system's for MENUBAR_DEFAULT. */
SOM_Scope ULONG SOMLINK wpfo_wpQueryMenuBarVisibility( WPFolder *somSelf )
{
    ULONG v = wrp_wps_folder_menu_bar_setting( somSelf );
    if( v == MENUBAR_DEFAULT ) v = wrp_wps_folder_menu_bars() ? MENUBAR_ON : MENUBAR_OFF;
    return( v );
}

SOM_Scope BOOL SOMLINK wpfo_wpSetMenuBarVisibility( WPFolder *somSelf, ULONG ulVisibility )
{
    if( ulVisibility != MENUBAR_ON && ulVisibility != MENUBAR_OFF && ulVisibility != MENUBAR_DEFAULT ) return( FALSE );
    WPFolderGetData( somSelf )->menuBar = ulVisibility == MENUBAR_ON    ? MENU_BAR_SHOWN
                                          : ulVisibility == MENUBAR_OFF ? MENU_BAR_HIDDEN
                                                                        : MENU_BAR_SYSTEM;
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

/* A view's menu bar (FID_MENU): the folder's menu bar items, the frame
 * told it has one. */
static void attach_menu_bar( HWND frame )
{
    HWND bar = WinCreateMenu( frame, NULL );
    if( !bar ) return;
    WinSetWindowBits( bar, QWL_STYLE, MS_ACTIONBAR, MS_ACTIONBAR );
    WinSetWindowUShort( bar, QWS_ID, FID_MENU );
    if( !wrp_wps_folder_menu( bar, MENU_FOLDERMENUBAR ) ) { WinDestroyWindow( bar ); return; }
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );
}

/* Most objects one Selected command takes (Warpine's own bound). */
#define MAX_SELECTED_OBJECTS 256

/* A command of the Selected pull-down: to every selected object of the
 * view; TRUE when one took it. The selection is collected first, each
 * object locked by its serial (a command such as Delete takes records out
 * of the view, and another thread may free an object meanwhile; round
 * five); Copy, Move and Create shadow ask one folder for them all (one
 * folder picker), the others go to each object. */
static BOOL selected_command( HWND frame, ULONG id )
{
    HWND            cnr = view_cnr( WinWindowFromID( frame, FID_CLIENT ) );
    PMINIRECORDCORE r;
    ULONG          *serials;
    WPObject      **objs;
    ULONG           n = 0, i;
    BOOL            any = FALSE;
    if( !cnr ) return( FALSE );
    serials = (ULONG *)SOMMalloc( MAX_SELECTED_OBJECTS * sizeof( ULONG ) );
    objs = (WPObject **)SOMMalloc( MAX_SELECTED_OBJECTS * sizeof( WPObject * ) );
    if( !serials || !objs ) { SOMFree( serials ); SOMFree( objs ); return( FALSE ); }
    for( r = next_selected( cnr, NULL ); r && n < MAX_SELECTED_OBJECTS; r = next_selected( cnr, r ) ) {
        WPObject *obj = (WPObject *)OBJECT_FROM_PREC( r );
        ULONG     s = obj ? wrp_wps_serial( obj ) : 0;
        if( s && ( objs[n] = wrp_wps_lock_serial( s ) ) != NULL ) serials[n++] = s;
    }
    if( id == WPMENUID_COPY || id == WPMENUID_MOVE || id == WPMENUID_CREATESHADOW ) {
        any = n > 0 && wrp_wps_pick_folders( objs, n, id ) != NULLHANDLE;
    } else {
        for( i = 0; i < n; i++ ) any = _wpMenuItemSelected( objs[i], frame, id ) || any;
    }
    /* Given back only to objects still live (a Delete may have freed one). */
    for( i = 0; i < n; i++ ) wrp_wps_unlock_serial( serials[i] );
    SOMFree( serials );
    SOMFree( objs );
    return( any );
}

HWND wrp_wps_desktop_view( void )
{
    return( desktop_view );
}

/* Session restore (ADR-0199): the records of the last session removed and
 * the user profile marked, so each program's Warpine records it as one of
 * its FCF_TASKLIST frames takes WM_SAVEAPPLICATION; the next desktop
 * clears the mark. */
void wrp_wps_mark_session( void )
{
    char key[16];
    int  n;
    /* The programs' records (P<n>) and the packages' by the Shell (S<n>,
     * ADR-0199 addendum). */
    for( n = 0; n < 2 * WRP_WPS_SESSION_ENTRIES; n++ ) {
        snprintf( key, sizeof( key ), "%c%d", n < WRP_WPS_SESSION_ENTRIES ? 'P' : 'S', n % WRP_WPS_SESSION_ENTRIES );
        PrfWriteProfileData( HINI_USERPROFILE, WRP_WPS_SESSION_APP, key, NULL, 0 );
    }
    PrfWriteProfileString( HINI_USERPROFILE, WRP_WPS_SESSION_APP, WRP_WPS_SESSION_MARK, "1" );
}

/* After Shut down's messages, the shell ends once the other programs have
 * closed, or after SHUTDOWN_WAIT_MS: meanwhile it still answers what they
 * ask of it as they close (a package's RecordSession, ADR-0199 addendum).
 * The wait runs on a thread of its own, which posts WM_QUIT. */
#define SHUTDOWN_STEP_MS 250
#define SHUTDOWN_WAIT_MS 10000
static HWND shutdown_frame;
static HAB  shutdown_hab;
static PID  shutdown_me;

/* Whether a program other than the shell still has a switch-list entry. */
static int others_running( void )
{
    ULONG    n = WinQuerySwitchList( shutdown_hab, NULL, 0 ), size, i;
    PSWBLOCK sw;
    int      found = 0;
    if( !n ) return( 0 );
    size = sizeof( SWBLOCK ) + n * sizeof( SWENTRY );
    if( !( sw = (PSWBLOCK)malloc( size ) ) ) return( 0 );
    n = WinQuerySwitchList( shutdown_hab, sw, size );
    for( i = 0; i < n && i < sw->cswentry && !found; i++ )
        found = sw->aswentry[i].swctl.hwnd && sw->aswentry[i].swctl.idProcess != shutdown_me;
    free( sw );
    return( found );
}

static VOID APIENTRY quit_when_closed( ULONG arg )
{
    ULONG waited;
    (void)arg;
    for( waited = 0; waited < SHUTDOWN_WAIT_MS && others_running(); waited += SHUTDOWN_STEP_MS ) DosSleep( SHUTDOWN_STEP_MS );
    WinPostMsg( shutdown_frame, WM_QUIT, 0, 0 );
}

void wrp_wps_quit_after_programs( HWND frame )
{
    TID tid = 0;
    shutdown_frame = frame;
    shutdown_hab = WinQueryAnchorBlock( frame );
    shutdown_me = 0;
    WinQueryWindowProcess( frame, &shutdown_me, &tid );
    if( DosCreateThread( &tid, quit_when_closed, 0, 0, SHUTDOWN_THREAD_STACK ) != NO_ERROR ) WinPostMsg( frame, WM_QUIT, 0, 0 );
}

/* Every other program with a switch-list entry, one not shown in the
 * Window List too, asked to save its state and close (WM_SAVEAPPLICATION,
 * WM_CLOSE to its frame: a program may still ask first, as at a close). */
void wrp_wps_close_programs( HWND frame )
{
    HAB      hab = WinQueryAnchorBlock( frame );
    PID      me = 0;
    TID      tid = 0;
    ULONG    n, i, size;
    PSWBLOCK sw;
    WinQueryWindowProcess( frame, &me, &tid );
    n = WinQuerySwitchList( hab, NULL, 0 );
    size = sizeof( SWBLOCK ) + n * sizeof( SWENTRY );
    if( !n || ( sw = (PSWBLOCK)malloc( size ) ) == NULL ) return;
    n = WinQuerySwitchList( hab, sw, size );
    for( i = 0; i < n && i < sw->cswentry; i++ ) {
        HWND h = sw->aswentry[i].swctl.hwnd;
        if( !h || sw->aswentry[i].swctl.idProcess == me ) continue;
        WinPostMsg( h, WM_SAVEAPPLICATION, 0, 0 );
        WinPostMsg( h, WM_CLOSE, 0, 0 );
    }
    free( sw );
}

/* Shut down (ADR-0190, Warpine's own session shut-down; the host machine's
 * power is not the shell's), the desktop's and the Task Bar's: once
 * confirmed, the session marked for recording (ADR-0199), every other
 * program asked to close, then the shell ends, with code 0, so its service
 * is not started again, once the others have closed
 * (wrp_wps_quit_after_programs). */
void wrp_wps_shut_down( HWND frame )
{
    if( WinMessageBox( HWND_DESKTOP, frame, "Close every program and end the session's desktop?", "Shut down", 0,
                       MB_YESNO | MB_ICONQUESTION | MB_MOVEABLE ) != MBID_YES )
        return;
    wrp_wps_mark_session();
    wrp_wps_close_programs( frame );
    wrp_wps_quit_after_programs( frame );
}

SOM_Scope BOOL SOMLINK wpfo_wpMenuItemSelected( WPFolder *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    HWND            cnr;
    PMINIRECORDCORE r;
    if( ulMenuId == WRP_WPS_MENUID_SHUTDOWN && hwndFrame && hwndFrame == desktop_view ) {
        wrp_wps_shut_down( hwndFrame );
        return( TRUE );
    }
    switch( ulMenuId ) {
    case WPMENUID_ICON:    return( _wpViewObject( somSelf, NULLHANDLE, OPEN_CONTENTS, 0 ) != NULLHANDLE );
    case WPMENUID_TREE:    return( _wpViewObject( somSelf, NULLHANDLE, OPEN_TREE, 0 ) != NULLHANDLE );
    case WPMENUID_DETAILS: return( _wpViewObject( somSelf, NULLHANDLE, OPEN_DETAILS, 0 ) != NULLHANDLE );
    case WPMENUID_REFRESH:
        refresh_views( somSelf );
        return( TRUE );
    case WPMENUID_FIND:
        /* Find... (round six): the dialog; the search runs from it. */
        return( wrp_wps_find_dialog( somSelf ) != NULLHANDLE );
    case WPMENUID_ARRANGE:
    case WPMENUID_ARRANGE + 0x100:
    case WRP_WPS_MENUID_ARRANGE_GRID:
    case WRP_WPS_MENUID_ARRANGE_SELECTED:
    case WPMENUID_SORT:
    case WPMENUID_SELALL:
    case WPMENUID_DESELALL:
        if( !( cnr = menu_cnr( somSelf, hwndFrame ) ) ) return( FALSE );
        /* Arrange: standard (the row too), on the grid, or the selected
         * objects only (round five). */
        if( ulMenuId == WPMENUID_ARRANGE || ulMenuId == WPMENUID_ARRANGE + 0x100 )
            return( (BOOL)LONGFROMMR( WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 ) ) );
        if( ulMenuId == WRP_WPS_MENUID_ARRANGE_GRID )
            return( (BOOL)LONGFROMMR( WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ), 0 ) ) );
        if( ulMenuId == WRP_WPS_MENUID_ARRANGE_SELECTED )
            return( (BOOL)LONGFROMMR( WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ),
                                                  MPFROMLONG( CMA_ARRANGESELECTED ) ) ) );
        if( ulMenuId == WPMENUID_SORT )
            return( (BOOL)LONGFROMMR( WinSendMsg( cnr, CM_SORTRECORD,
                                                  MPFROMP( view_of_cnr( somSelf, cnr ) == OPEN_DETAILS ? by_details_sort : by_sort ), 0 ) ) );
        for( r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
             r && r != (PMINIRECORDCORE)-1;
             r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
            WinSendMsg( cnr, CM_SETRECORDEMPHASIS, MPFROMP( r ),
                        MPFROM2SHORT( ulMenuId == WPMENUID_SELALL, CRA_SELECTED ) );
        }
        return( TRUE );
    default:
        return( WPFolder_parent_WPFileSystem_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
    }
}

/* ---- M_WPFolder ---- */

/* The title the Reference gives the class's template. */
/* Folders show Breeze's folder (ADR-0164). */
SOM_Scope HPOINTER SOMLINK wpfoM_wpclsQueryIcon( M_WPFolder *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "folder", SPTR_FOLDER ) );
}

SOM_Scope PSZ SOMLINK wpfoM_wpclsQueryTitle( M_WPFolder *somSelf )
{
    (void)somSelf;
    return( "Folder" );
}

/* A folder opens on its contents (icon view). */
SOM_Scope ULONG SOMLINK wpfoM_wpclsQueryDefaultView( M_WPFolder *somSelf )
{
    (void)somSelf;
    return( OPEN_CONTENTS );
}

/* The help panel of folders in Warpine's WPHELP.HLP (ADR-0143). */
SOM_Scope ULONG SOMLINK wpfoM_wpclsQueryDefaultHelp( M_WPFolder *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_FOLDER, HelpPanelId, HelpLibrary ) );
}

/* ---- Its look: the icon view's format, include filters, background ----
 * (round seven S5, ADR-0144 addendum 2026-12-16; Warpine's own design
 * behind the Reference's wpSetFldrAttr / wpQueryFldrAttr and Warp 4's
 * wpSetFldrBackground / wpQueryFldrBackground, ICONVIEW= and BACKGROUND=,
 * unverified):
 * - the icon view's format, CV_ICON (non-grid), CV_NAME (non-flowed) or
 *   CV_NAME | CV_FLOW (flowed), with CV_MINI for small icons; icon
 *   positions (.ICONPOS) are placed and stored in the non-grid format
 *   only;
 * - include filters: name patterns ("*", "?", case ignored, separated by
 *   commas) an object's title must match to show in the icon and details
 *   views; none shows every object;
 * - the background of the icon views: a colour (0xRRGGBB, or
 *   USE_GLOBAL_COLOR), and with BACKGROUND_IMAGE a .BMP file read whole
 *   (at most BG_FILE_MAX bytes, uncompressed, 1, 4, 8 or 24 bits a pel)
 *   drawn in the middle, tiled, or scaled to 1 / scale factor of the
 *   view and tiled; the container is subclassed for CM_PAINTBACKGROUND
 *   (CA_OWNERPAINTBACKGROUND), its bitmap read at the first paint;
 * - all kept with the folder's state (its WARPINE.WPSTATE EA). */
#define FLDR_KEY_ICONATTR 4
#define FLDR_KEY_INCLUDE  5
#define FLDR_KEY_BGIMAGE  6
#define FLDR_KEY_BGMODE   7
#define FLDR_KEY_BGSCALE  8
#define FLDR_KEY_BGTYPE   9
#define FLDR_KEY_BGCOLOR  10
#define FLDR_KEY_CRITERIA 13
#define ICON_FORMAT_BITS  ( CV_ICON | CV_NAME | CV_FLOW | CV_MINI )
#define TREE_VIEW_ATTR    ( CV_TREE | CV_ICON | CA_TREELINE )
#define DETAILS_VIEW_ATTR ( CV_DETAIL | CA_DETAILSVIEWTITLES )
#define TREE_ATTR_BITS    ( CV_TREE | CV_ICON | CV_TEXT | CV_MINI | CA_TREELINE )
#define DETAILS_ATTR_BITS ( CV_DETAIL | CA_DETAILSVIEWTITLES | CV_MINI )
/* A presentation font, "points.face" (PP_FONTNAMESIZE), with its NUL. */
#define FONT_NAME_MAX     64
/* A normal-size icon in the tree view (the container's own size for its
 * other views); TREEVIEW=MINI leaves the container's small one. */
#define TREE_NORMAL_ICON  32
#define FLDR_KEY_ICONHIDDEN  15
#define FLDR_KEY_TREEATTR    16
#define FLDR_KEY_DETAILSATTR 17
#define FLDR_KEY_FONT        18   /* 18, 19, 20: the icon, tree, details views' */
#define RGB_BITS          0xFFFFFFL
#define BG_SCALE_MAX      16
#define BG_FILE_MAX       ( 16UL * 1024 * 1024 )
/* A bitmap's largest side; the least side of a tile (a smaller image is
 * tiled into one that size first); the most tiles one paint draws. */
#define BG_SIDE_MAX       8192
#define BG_TILE_MIN       128
#define BG_TILES_MAX      4096
/* The .BMP file header (OS/2 2.0's BITMAPFILEHEADER2 and Windows' share
 * it): 'BM', the size, two hot-spot words, the bits' offset; then the
 * info header, its cbFix first. */
#define BMP_FILE_HEADER   14
#define BMP_OFF_BITS      10
#define BMP_INFO_MIN      12
#define BMP_INFO2_MIN     16   /* BITMAPINFOHEADER2's shortest */
#define BMP_INFO2_MAX     64
/* BITMAPINFOHEADER2's ulCompression and cbImage (the compressed data's
 * length), and the header length that holds them. */
#define BMP_COMPRESSION   16
#define BMP_IMAGE_LEN     20
#define BMP_INFO_RLE      24
#define BMP_CLR_USED      32   /* cclrUsed, in headers of 36 bytes and more */
#define BMP_TABLE_MAX     ( 256 * 4 )   /* the longest colour table */

typedef struct WrpFolderLook {
    ULONG attr;
    char  include[CCHMAXPATH];
    char  image[CCHMAXPATH];
    ULONG mode, scale, type;
    LONG  color;
    char  criteria[CCHMAXPATH];
    /* Round eight S3: the icon view's icons hidden (ICONVIEW=INVISIBLE),
     * the tree and details views' attributes (TREEVIEW=, DETAILSVIEW=),
     * each view's font (ICONFONT=, TREEFONT=, DETAILSFONT=; "" the
     * system's). */
    BOOL  hidden;
    ULONG tree_attr, details_attr;
    char  font[3][FONT_NAME_MAX];
} WrpFolderLook;

static const WrpFolderLook default_look = { CV_ICON, "", "", BACKGROUND_NORMAL_IMAGE, 1, BACKGROUND_COLOR_ONLY,
                                            USE_GLOBAL_COLOR, "", FALSE, TREE_VIEW_ATTR, DETAILS_VIEW_ATTR | CV_MINI,
                                            { "", "", "" } };

/* The folder's look, made at first need; NULL without memory. */
static WrpFolderLook *look_of( WPFolder *somSelf )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderLook *made, *l;
    if( _look ) return( (WrpFolderLook *)_look );
    if( !( made = (WrpFolderLook *)SOMMalloc( sizeof( *made ) ) ) ) return( NULL );
    *made = default_look;
    DosEnterCritSec();
    if( !_look ) { _look = made; made = NULL; }
    l = (WrpFolderLook *)_look;
    DosExitCritSec();
    if( made ) SOMFree( made );
    return( l );
}

/* A copy of the look, taken in a critical section. */
static void read_look( WPFolder *somSelf, WrpFolderLook *out )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    DosEnterCritSec();
    *out = _look ? *(WrpFolderLook *)_look : default_look;
    DosExitCritSec();
}

static BOOL valid_format( ULONG fmt )
{
    return( fmt == CV_ICON || fmt == ( CV_ICON | CV_MINI ) || ( fmt & ~( CV_FLOW | CV_MINI ) ) == CV_NAME );
}

static BOOL icon_layout( HWND cnr )
{
    CNRINFO ci;
    memset( &ci, 0, sizeof( ci ) );
    if( !WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMSHORT( sizeof( ci ) ) ) ) return( TRUE );
    return( ( ci.flWindowAttr & CV_ICON ) && !( ci.flWindowAttr & CV_TREE ) );
}

/* ---- Include criteria (round eight S2; Warpine's own design, unverified) ----
 * The Reference describes CRITERIA records (a details field, CMP_* and
 * CRITERIA_AND / CRITERIA_OR) but no method that gives a folder its list,
 * so a folder keeps its criteria as text with its look: terms joined by
 * " and " / " or " (case ignored), taken left to right with no
 * precedence, each a details field's title (WPObject's and WPFileSystem's
 * sortable fields: Title, Class, Name, Size, Last write date / time), a
 * comparison (=, <>, <, >, <=, >=) and a value: text, a number, a date
 * YYYY-MM-DD or a time HH:MM:SS by the field's type. A field's
 * CLASSFIELDINFO pfnCompare compares when it has one (the field's value
 * and the criterion's: two strings for a string field, else pointers to
 * the two values; CMP_EQUAL / CMP_GREATER / CMP_LESS back); else by type,
 * text without case, = and <> on text taking "*" and "?" patterns. A
 * WPFileSystem field holds for file-system objects only: another object
 * fails that term. */
#define CRITERIA_MAX       8
#define CRITERION_TEXT_MAX 64
enum { CRIT_EQ, CRIT_NE, CRIT_LT, CRIT_GT, CRIT_LE, CRIT_GE };

typedef struct {
    ULONG field;    /* index in WPFileSystem's sort table */
    ULONG op;       /* CRIT_* */
    BOOL  join_or;  /* joined to the terms before it by "or" */
    union { ULONG n; CDATE d; CTIME t; } v;
    char  text[CRITERION_TEXT_MAX];
} Criterion;

static int skip_blanks( const char *t, int i )
{
    while( t[i] == ' ' || t[i] == '\t' ) i++;
    return( i );
}

/* Where the next " and " / " or " is in t from i (its start, its length
 * and whether it is "or"), or -1. */
static int next_join( const char *t, int i, int *len, BOOL *join_or )
{
    for( ; t[i]; i++ ) {
        if( t[i] != ' ' ) continue;
        if( strnicmp( t + i, " and ", 5 ) == 0 ) { *len = 5; *join_or = FALSE; return( i ); }
        if( strnicmp( t + i, " or ", 4 ) == 0 ) { *len = 4; *join_or = TRUE; return( i ); }
    }
    return( -1 );
}

/* A term's value of type `type` into c (FALSE when it is not one). */
static BOOL criterion_value( Criterion *c, ULONG type, const char *v )
{
    unsigned a, b, d;
    char     rest;
    size_t   n = strlen( v );
    if( n >= CRITERION_TEXT_MAX ) return( FALSE );
    memcpy( c->text, v, n + 1 );
    switch( type ) {
    case CFA_STRING: return( TRUE );
    case CFA_ULONG: {
        char         *end;
        unsigned long x;
        if( !n || v[0] < '0' || v[0] > '9' ) return( FALSE );
        x = strtoul( v, &end, 10 );
        if( *end || x > 0xFFFFFFFFUL ) return( FALSE );
        c->v.n = (ULONG)x;
        return( TRUE );
    }
    case CFA_DATE:
        if( sscanf( v, "%4u-%2u-%2u%c", &a, &b, &d, &rest ) != 3 || !a || !b || b > 12 || !d || d > 31 ) return( FALSE );
        c->v.d.year = (USHORT)a;
        c->v.d.month = (UCHAR)b;
        c->v.d.day = (UCHAR)d;
        return( TRUE );
    case CFA_TIME:
        if( sscanf( v, "%2u:%2u:%2u%c", &a, &b, &d, &rest ) != 3 || a > 23 || b > 59 || d > 59 ) return( FALSE );
        c->v.t.hours = (UCHAR)a;
        c->v.t.minutes = (UCHAR)b;
        c->v.t.seconds = (UCHAR)d;
        return( TRUE );
    }
    return( FALSE );
}

/* One term, t[from, to), into c. */
static BOOL parse_term( const SortTable *t, const char *text, int from, int to, Criterion *c )
{
    static const struct { const char *s; ULONG op; } ops[] = {
        { "<>", CRIT_NE }, { "<=", CRIT_LE }, { ">=", CRIT_GE }, { "=", CRIT_EQ }, { "<", CRIT_LT }, { ">", CRIT_GT },
    };
    char  term[CCHMAXPATH], *title_end, *value;
    int   at = -1, len = 0, i, k;
    ULONG f;
    if( to - from <= 0 || to - from >= (int)sizeof( term ) ) return( FALSE );
    memcpy( term, text + from, (size_t)( to - from ) );
    term[to - from] = '\0';
    /* The first comparison sign, the longest form there. */
    for( i = 0; term[i] && at < 0; i++ ) {
        for( k = 0; k < (int)( sizeof( ops ) / sizeof( ops[0] ) ); k++ ) {
            size_t n = strlen( ops[k].s );
            if( strncmp( term + i, ops[k].s, n ) == 0 ) {
                at = i;
                len = (int)n;
                c->op = ops[k].op;
                break;
            }
        }
    }
    if( at <= 0 ) return( FALSE );
    title_end = term + at;
    while( title_end > term && ( title_end[-1] == ' ' || title_end[-1] == '\t' ) ) title_end--;
    *title_end = '\0';
    value = term + skip_blanks( term, at + len );
    for( i = (int)strlen( value ); i > 0 && ( value[i - 1] == ' ' || value[i - 1] == '\t' ); i-- ) value[i - 1] = '\0';
    for( f = 0; f < t->count && stricmp( t->field[f].title ? t->field[f].title : "", term + skip_blanks( term, 0 ) ) != 0; f++ ) {}
    if( f >= t->count ) return( FALSE );
    c->field = f;
    return( criterion_value( c, t->field[f].type, value ) );
}

/* The terms of criteria text into out (up to max; NULL only checks):
 * their number, 0 for none, or -1 when the text is not criteria. */
static int parse_criteria( const SortTable *t, const char *text, Criterion *out, int max )
{
    Criterion        c;
    int              n = 0, i, len = 0, end;
    BOOL             join_or = FALSE, next_or = FALSE;
    if( !text ) return( -1 );
    i = skip_blanks( text, 0 );
    if( !text[i] ) return( 0 );
    if( !t ) return( -1 );
    for( ;; ) {
        end = next_join( text, i, &len, &next_or );
        memset( &c, 0, sizeof( c ) );
        c.join_or = join_or;
        if( n >= CRITERIA_MAX || !parse_term( t, text, i, end < 0 ? (int)strlen( text ) : end, &c ) ) return( -1 );
        if( out && n < max ) out[n] = c;
        n++;
        if( end < 0 ) return( n );
        join_or = next_or;
        i = skip_blanks( text, end + len );
    }
}

/* CMP_EQUAL / CMP_GREATER / CMP_LESS (the Reference's FNCOMPARE result). */
#define CMP_RESULT( r ) ( (r) == CMP_GREATER ? 1 : (r) == CMP_LESS ? -1 : 0 )

/* Whether obj meets term c. */
static BOOL meets( const SortTable *t, WPObject *obj, const Criterion *c, PBYTE details, ULONG object_size )
{
    const SortField *f;
    PBYTE            at, value;
    PSZ              text = (PSZ)c->text;
    int              r;
    if( !t || c->field >= t->count ) return( FALSE );
    f = &t->field[c->field];
    /* The details class's own fields: its objects only. */
    if( f->offset >= object_size && !_somIsA( obj, t->cls ) ) return( FALSE );
    at = details + f->offset;
    value = f->type == CFA_STRING ? (PBYTE)&text : (PBYTE)&c->v;
    if( f->compare ) {
        LONG got = f->type == CFA_STRING ? f->compare( *(PSZ *)at, text ) : f->compare( at, value );
        r = CMP_RESULT( got );
    } else if( f->type == CFA_STRING && ( c->op == CRIT_EQ || c->op == CRIT_NE ) ) {
        BOOL same = *(PSZ *)at && wrp_wps_name_matches( text, *(PSZ *)at );
        return( c->op == CRIT_EQ ? same : !same );
    } else {
        r = compare_typed( f->type, at, value );
    }
    switch( c->op ) {
    case CRIT_EQ: return( r == 0 );
    case CRIT_NE: return( r != 0 );
    case CRIT_LT: return( r < 0 );
    case CRIT_GT: return( r > 0 );
    case CRIT_LE: return( r <= 0 );
    case CRIT_GE: return( r >= 0 );
    }
    return( FALSE );
}

/* Whether obj meets the criteria text (none: it does). */
static BOOL meets_criteria( WPFolder *folder, WPObject *obj, const char *text )
{
    const SortTable *t = sort_table_of( (SOMClass *)_wpQueryFldrDetailsClass( folder ) );
    Criterion c[CRITERIA_MAX];
    BYTE      details[WRP_WPS_DETAILS_MAX];
    ULONG     object_size = 0;
    int       n = t ? parse_criteria( t, text, c, CRITERIA_MAX ) : 0, i;
    BOOL      result;
    if( n <= 0 ) return( TRUE );
    _wpclsQueryDetailsInfo( _WPObject, NULL, &object_size );
    if( !object_details( obj, details ) ) return( FALSE );
    result = meets( t, obj, &c[0], details, object_size );
    for( i = 1; i < n; i++ ) {
        BOOL m = meets( t, obj, &c[i], details, object_size );
        result = c[i].join_or ? ( result || m ) : ( result && m );
    }
    return( result );
}

static BOOL included( WPFolder *somSelf, WPObject *obj )
{
    WrpFolderLook l;
    PSZ           title;
    read_look( somSelf, &l );
    if( l.include[0] && !( ( title = _wpQueryTitle( obj ) ) != NULL && wrp_wps_name_matches( l.include, title ) ) ) return( FALSE );
    return( meets_criteria( somSelf, obj, l.criteria ) );
}

/* The icon view's attributes as its container takes them: the format,
 * or with its icons hidden the text view (flowed when the format is). */
static ULONG icon_attr( const WrpFolderLook *l )
{
    return( l->hidden ? CV_TEXT | ( l->attr & CV_FLOW ) : l->attr );
}

/* CA_OWNERPAINTBACKGROUND when the folder has a background image: every
 * view draws it (round eight S5; the icon view's alone before). */
static ULONG background_bit( const WrpFolderLook *l )
{
    return( l->type == BACKGROUND_IMAGE && l->image[0] ? CA_OWNERPAINTBACKGROUND : 0 );
}

static ULONG view_attr( WPFolder *somSelf, ULONG ulView )
{
    WrpFolderLook l;
    read_look( somSelf, &l );
    if( ulView == OPEN_TREE ) return( l.tree_attr | background_bit( &l ) );
    if( ulView == OPEN_DETAILS ) return( l.details_attr | background_bit( &l ) );
    if( ulView != OPEN_CONTENTS ) return( 0 );
    return( icon_attr( &l ) | background_bit( &l ) );
}

/* The icon view's format, kept while its icons are hidden (the View
 * page's format buttons). */
ULONG wrp_wps_folder_icon_format( void *folder )
{
    WrpFolderLook l;
    read_look( (WPFolder *)folder, &l );
    return( l.attr );
}

/* Which of the look's fonts view ulView has (-1: none). */
static int font_slot( ULONG ulView )
{
    return( ulView == OPEN_CONTENTS ? 0 : ulView == OPEN_TREE ? 1 : ulView == OPEN_DETAILS ? 2 : -1 );
}

/* A view's container in the look's font for it (none: the system's) and,
 * a tree view, with its icon size. */
static void view_font_and_size( WPFolder *somSelf, HWND cnr, ULONG ulView )
{
    WrpFolderLook l;
    int           slot = font_slot( ulView );
    read_look( somSelf, &l );
    if( slot < 0 ) return;
    if( l.font[slot][0] ) WinSetPresParam( cnr, PP_FONTNAMESIZE, (ULONG)strlen( l.font[slot] ) + 1, l.font[slot] );
    else WinRemovePresParam( cnr, PP_FONTNAMESIZE );
    if( ulView == OPEN_TREE ) {
        CNRINFO ci;
        memset( &ci, 0, sizeof( ci ) );
        ci.cb = sizeof( ci );
        ci.flWindowAttr = l.tree_attr | background_bit( &l );
        if( !( l.tree_attr & CV_MINI ) ) ci.slTreeBitmapOrIcon.cx = ci.slTreeBitmapOrIcon.cy = TREE_NORMAL_ICON;
        WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR | CMA_SLTREEBITMAPORICON ) );
    } else if( ulView == OPEN_DETAILS ) {
        CNRINFO ci;
        memset( &ci, 0, sizeof( ci ) );
        ci.cb = sizeof( ci );
        ci.flWindowAttr = l.details_attr | background_bit( &l );
        WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    }
}

/* A font name a view takes: "points.face", at most FONT_NAME_MAX - 1
 * characters ("" for the system's). */
static BOOL valid_font( const char *font )
{
    size_t n = strlen( font ), i = 0;
    if( !n ) return( TRUE );
    if( n >= FONT_NAME_MAX ) return( FALSE );
    while( font[i] >= '0' && font[i] <= '9' ) i++;
    if( !i || font[i] != '.' || !font[i + 1] ) return( FALSE );
    for( ; i < n; i++ ) {
        if( (unsigned char)font[i] < ' ' ) return( FALSE );
    }
    return( TRUE );
}

/* The font of view ulView (OPEN_CONTENTS, OPEN_TREE, OPEN_DETAILS) into
 * out; "" for the system's. */
void wrp_wps_folder_font( void *folder, ULONG ulView, char *out, ULONG cb )
{
    WrpFolderLook l;
    int           slot = font_slot( ulView );
    read_look( (WPFolder *)folder, &l );
    if( cb ) snprintf( out, cb, "%s", slot >= 0 ? l.font[slot] : "" );
}

static void restyle_views( WPFolder *somSelf );

/* A view's font (ICONFONT= / TREEFONT= / DETAILSFONT=, the View pages),
 * applied to its open views at once; FALSE for a name that is not one. */
BOOL wrp_wps_set_folder_font( void *folder, ULONG ulView, const char *font )
{
    WPFolder      *somSelf = (WPFolder *)folder;
    WrpFolderLook *l;
    int            slot = font_slot( ulView );
    if( slot < 0 || !font || !valid_font( font ) || !( l = look_of( somSelf ) ) ) return( FALSE );
    DosEnterCritSec();
    strcpy( l->font[slot], font );
    DosExitCritSec();
    restyle_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

/* -- The icon views' backgrounds: their containers, subclassed -- */

typedef struct WrpBgView {
    struct WrpBgView *next;
    HWND              cnr;
    PFNWP             old;
    HBITMAP           hbm, tile;
    BOOL              failed;
    LONG              cx, cy, tcx, tcy;
    char              image[CCHMAXPATH];
    ULONG             mode, scale;
    LONG              color;
} WrpBgView;

static WrpBgView *bg_views;

static ULONG get_le( const unsigned char *p, int n )
{
    ULONG v = 0;
    while( n-- ) v = ( v << 8 ) | p[n];
    return( v );
}

/* A .BMP file read into a bitmap for `hps`; NULLHANDLE when it cannot be
 * read or is not a bitmap Warpine draws. */
static HBITMAP load_bmp( HPS hps, const char *path, LONG *pcx, LONG *pcy )
{
    HFILE          f;
    ULONG          action, got = 0, size, off, fix, cx, cy, planes, bits, row;
    FILESTATUS3    st;
    unsigned char *buf;
    HBITMAP        hbm = NULLHANDLE;
    if( DosOpen( (PSZ)path, &f, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, NULL ) != NO_ERROR ) return( NULLHANDLE );
    if( DosQueryFileInfo( f, FIL_STANDARD, &st, sizeof( st ) ) != NO_ERROR || st.cbFile < BMP_FILE_HEADER + BMP_INFO_MIN
        || st.cbFile > BG_FILE_MAX || !( buf = (unsigned char *)SOMMalloc( st.cbFile + BMP_TABLE_MAX ) ) ) {
        DosClose( f );
        return( NULLHANDLE );
    }
    size = st.cbFile;
    /* GpiCreateBitmap reads a whole table's bytes after the header, even
     * when cclrUsed names fewer: zeros past the file keep that read in
     * the block. */
    memset( buf + size, 0, BMP_TABLE_MAX );
    if( DosRead( f, buf, size, &got ) != NO_ERROR ) got = 0;
    DosClose( f );
    off = get_le( buf + BMP_OFF_BITS, 4 );
    fix = get_le( buf + BMP_FILE_HEADER, 4 );
    /* The header lengths PM reads: 12, or 16 to 64 (code review
     * 2026-12-16: a length of 13 to 15 read past the file's bytes). */
    if( got == size && buf[0] == 'B' && buf[1] == 'M'
        && ( fix == BMP_INFO_MIN || ( fix >= BMP_INFO2_MIN && fix <= BMP_INFO2_MAX ) ) && fix <= size - BMP_FILE_HEADER
        && off >= BMP_FILE_HEADER + fix && off < size ) {
        const unsigned char *h = buf + BMP_FILE_HEADER;
        BOOL old = fix == BMP_INFO_MIN;
        cx = old ? get_le( h + 4, 2 ) : get_le( h + 4, 4 );
        cy = old ? get_le( h + 6, 2 ) : get_le( h + 8, 4 );
        planes = old ? get_le( h + 8, 2 ) : get_le( h + 12, 2 );
        bits = old ? get_le( h + 10, 2 ) : get_le( h + 14, 2 );
        /* Uncompressed (ulCompression 0, when the header has it), or
         * run-length encoded 4- and 8-bit pels (BCA_RLE4 / BCA_RLE8, the
         * values Windows' BI_RLE4 / BI_RLE8 share) whose header gives
         * their length (cbImage; round eight S5). */
        ULONG comp = fix >= BMP_COMPRESSION + 4 ? get_le( h + BMP_COMPRESSION, 4 ) : 0;
        ULONG image = fix >= BMP_INFO_RLE ? get_le( h + BMP_IMAGE_LEN, 4 ) : 0;
        BOOL  rle = ( comp == BCA_RLE8 && bits == 8 ) || ( comp == BCA_RLE4 && bits == 4 );
        if( cx && cy && cx <= BG_SIDE_MAX && cy <= BG_SIDE_MAX && planes == 1
            && ( bits == 1 || bits == 4 || bits == 8 || bits == 24 ) && ( comp == 0 || rle ) ) {
            /* The colour table after the header, before the bits (code
             * review 2026-12-16): 2^bits entries (3 bytes each in the old
             * header, else 4), or cclrUsed when it names fewer, as
             * GpiCreateBitmap takes it. */
            ULONG used = fix >= BMP_CLR_USED + 4 ? get_le( h + BMP_CLR_USED, 4 ) : 0;
            ULONG entries = bits <= 8 ? ( used && used < ( 1UL << bits ) ? used : 1UL << bits ) : 0;
            ULONG table = entries * ( old ? 3 : 4 );
            row = ( cx * bits + 31 ) / 32 * 4;
            /* The pels lie in the file: all rows, or the compressed
             * stream's cbImage bytes (GpiCreateBitmap reads that many). */
            if( off >= BMP_FILE_HEADER + fix + table && ( rle ? image && image <= size - off : row * cy <= size - off ) ) {
                hbm = GpiCreateBitmap( hps, (PBITMAPINFOHEADER2)h, CBM_INIT, buf + off, (PBITMAPINFO2)h );
                if( hbm == GPI_ERROR ) hbm = NULLHANDLE;
                *pcx = (LONG)cx;
                *pcy = (LONG)cy;
            }
        }
    }
    SOMFree( buf );
    return( hbm );
}

/* The tiled mode's tile: the image itself, or for one smaller than
 * BG_TILE_MIN that image tiled into a bitmap of at least that size (in a
 * memory PS), so a paint draws few tiles. */
static void make_tile( WrpBgView *v )
{
    HAB               hab = WinQueryAnchorBlock( v->cnr );
    LONG              kx = ( BG_TILE_MIN + v->cx - 1 ) / v->cx, ky = ( BG_TILE_MIN + v->cy - 1 ) / v->cy, i, j;
    SIZEL             sz = { 0, 0 };
    BITMAPINFOHEADER2 bmih;
    HDC               hdc;
    HPS               hps;
    POINTL            at;
    v->tile = v->hbm;
    v->tcx = v->cx;
    v->tcy = v->cy;
    if( kx == 1 && ky == 1 ) return;
    if( !( hdc = DevOpenDC( hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE ) ) ) return;
    if( ( hps = GpiCreatePS( hab, hdc, &sz, PU_PELS | GPIT_MICRO | GPIA_ASSOC ) ) != NULLHANDLE ) {
        HBITMAP big;
        memset( &bmih, 0, sizeof( bmih ) );
        bmih.cbFix = sizeof( bmih );
        bmih.cx = (ULONG)( v->cx * kx );
        bmih.cy = (ULONG)( v->cy * ky );
        bmih.cPlanes = 1;
        bmih.cBitCount = 24;
        big = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
        if( big && big != GPI_ERROR && GpiSetBitmap( hps, big ) != HBM_ERROR ) {
            for( j = 0; j < ky; j++ ) {
                for( i = 0; i < kx; i++ ) {
                    at.x = i * v->cx;
                    at.y = j * v->cy;
                    WinDrawBitmap( hps, v->hbm, NULL, &at, 0, 0, DBM_NORMAL );
                }
            }
            GpiSetBitmap( hps, NULLHANDLE );
            v->tile = big;
            v->tcx = v->cx * kx;
            v->tcy = v->cy * ky;
        } else if( big && big != GPI_ERROR ) {
            GpiDeleteBitmap( big );
        }
        GpiDestroyPS( hps );
    }
    DevCloseDC( hdc );
}

/* CM_PAINTBACKGROUND: the colour, then the image as its mode says; FALSE
 * (the container's own background) when there is no image to draw. */
static BOOL paint_background( WrpBgView *v, POWNERBACKGROUND ob )
{
    RECTL  r, fill;
    POINTL at;
    LONG   w, h, x, y, n = 0;
    if( !ob || !ob->hps ) return( FALSE );
    if( !v->hbm && !v->failed ) {
        v->hbm = load_bmp( ob->hps, v->image, &v->cx, &v->cy );
        v->failed = v->hbm == NULLHANDLE;
    }
    if( !v->hbm ) return( FALSE );
    WinQueryWindowRect( v->cnr, &r );
    w = r.xRight - r.xLeft;
    h = r.yTop - r.yBottom;
    fill = ob->rclBackground;
    if( v->color != USE_GLOBAL_COLOR ) {
        GpiCreateLogColorTable( ob->hps, 0, LCOLF_RGB, 0, 0, NULL );
        WinFillRect( ob->hps, &fill, v->color & RGB_BITS );
    } else {
        WinFillRect( ob->hps, &fill, SYSCLR_WINDOW );
    }
    if( v->mode == BACKGROUND_TILED_IMAGE ) {
        if( !v->tile ) make_tile( v );
        /* From the top left, as the view's records are laid out. */
        for( y = 0; y < h && n < BG_TILES_MAX; y += v->tcy ) {
            for( x = 0; x < w && n < BG_TILES_MAX; x += v->tcx, n++ ) {
                at.x = x;
                at.y = h - y - v->tcy;
                WinDrawBitmap( ob->hps, v->tile, NULL, &at, 0, 0, DBM_NORMAL );
            }
        }
    } else if( v->mode == BACKGROUND_SCALED_IMAGE ) {
        LONG k = (LONG)v->scale, i, j;
        for( j = 0; j < k; j++ ) {
            for( i = 0; i < k; i++ ) {
                RECTL dst;
                dst.xLeft = w * i / k;
                dst.xRight = w * ( i + 1 ) / k;
                dst.yBottom = h * j / k;
                dst.yTop = h * ( j + 1 ) / k;
                WinDrawBitmap( ob->hps, v->hbm, NULL, (PPOINTL)&dst, 0, 0, DBM_STRETCH );
            }
        }
    } else {
        at.x = ( w - v->cx ) / 2;
        at.y = ( h - v->cy ) / 2;
        WinDrawBitmap( ob->hps, v->hbm, NULL, &at, 0, 0, DBM_NORMAL );
    }
    return( TRUE );
}

static void drop_bitmaps( WrpBgView *v )
{
    if( v->tile && v->tile != v->hbm ) GpiDeleteBitmap( v->tile );
    if( v->hbm ) GpiDeleteBitmap( v->hbm );
    v->hbm = v->tile = NULLHANDLE;
}

static WrpBgView *bg_view_locked( HWND cnr )
{
    WrpBgView *v;
    for( v = bg_views; v && v->cnr != cnr; v = v->next ) {}
    return( v );
}

static MRESULT EXPENTRY bg_cnr_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WrpBgView *v, **at;
    PFNWP      old;
    MRESULT    mr;
    DosEnterCritSec();
    v = bg_view_locked( hwnd );
    old = v ? v->old : WinDefWindowProc;
    DosExitCritSec();
    /* The view's own thread is the only one to paint, change or end it. */
    if( v && msg == CM_PAINTBACKGROUND ) return( MRFROMLONG( paint_background( v, (POWNERBACKGROUND)PVOIDFROMMP( mp1 ) ) ) );
    if( v && msg == WM_DESTROY ) {
        mr = old( hwnd, msg, mp1, mp2 );
        DosEnterCritSec();
        for( at = &bg_views; *at && *at != v; at = &( *at )->next ) {}
        if( *at ) *at = v->next;
        DosExitCritSec();
        drop_bitmaps( v );
        SOMFree( v );
        return( mr );
    }
    return( old( hwnd, msg, mp1, mp2 ) );
}

/* A view's container in the folder's look: its format, colour and image
 * (the bitmap read again at the next paint when it changed); tree and
 * details views too since round eight S5. */
static void dress_view( WPFolder *somSelf, HWND cnr, BOOL desktop, ULONG ulView )
{
    WrpFolderLook l;
    CNRINFO       ci;
    WrpBgView    *v;
    BOOL          image;
    read_look( somSelf, &l );
    image = l.type == BACKGROUND_IMAGE && l.image[0];
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = view_attr( somSelf, ulView );
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    if( l.color != USE_GLOBAL_COLOR ) {
        ULONG rgb = (ULONG)l.color & RGB_BITS;
        WinRemovePresParam( cnr, PP_BACKGROUNDCOLORINDEX );
        WinSetPresParam( cnr, PP_BACKGROUNDCOLOR, sizeof( rgb ), &rgb );
    } else {
        WinRemovePresParam( cnr, PP_BACKGROUNDCOLOR );
        if( desktop ) {
            ULONG bg = SYSCLR_BACKGROUND;
            WinSetPresParam( cnr, PP_BACKGROUNDCOLORINDEX, sizeof( bg ), &bg );
        }
    }
    DosEnterCritSec();
    v = bg_view_locked( cnr );
    DosExitCritSec();
    if( !v && image && ( v = (WrpBgView *)SOMMalloc( sizeof( *v ) ) ) != NULL ) {
        memset( v, 0, sizeof( *v ) );
        v->cnr = cnr;
        DosEnterCritSec();
        v->next = bg_views;
        bg_views = v;
        DosExitCritSec();
        v->old = WinSubclassWindow( cnr, bg_cnr_proc );
    }
    if( v ) {
        if( strcmp( v->image, l.image ) != 0 || !image ) {
            drop_bitmaps( v );
            v->failed = FALSE;
        }
        strcpy( v->image, image ? l.image : "" );
        v->mode = l.mode;
        v->scale = l.scale;
        v->color = l.color;
    }
    WinInvalidateRect( cnr, NULL, TRUE );
}

/* Every open view in the look again, an icon view arranged. */
static void restyle_views( WPFolder *somSelf )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( !v->hwndCnr ) continue;
        view_font_and_size( somSelf, v->hwndCnr, v->view );
        dress_view( somSelf, v->hwndCnr, wrp_wps_is_desktop_view( v->handle ), v->view );
        if( v->view != OPEN_CONTENTS ) continue;
        WinSendMsg( v->hwndCnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 );
        place_icons( somSelf, v->hwndCnr );
    }
}

/* -- The methods -- */

SOM_Scope ULONG SOMLINK wpfo_wpQueryFldrAttr( WPFolder *somSelf, ULONG ulView )
{
    WrpFolderLook l;
    if( ulView != OPEN_CONTENTS ) return( view_attr( somSelf, ulView ) & ~CA_OWNERPAINTBACKGROUND );
    read_look( somSelf, &l );
    return( icon_attr( &l ) );
}

/* Whether tree view attributes a are some: the tree with lines or none,
 * normal, small (CV_MINI) or no icons (CV_TEXT). */
static BOOL valid_tree_attr( ULONG a )
{
    return( !( a & ~(ULONG)TREE_ATTR_BITS ) && ( a & CV_TREE ) && ( ( a & CV_ICON ) != 0 ) != ( ( a & CV_TEXT ) != 0 )
            && !( ( a & CV_TEXT ) && ( a & CV_MINI ) ) );
}

static BOOL valid_details_attr( ULONG a )
{
    return( !( a & ~(ULONG)DETAILS_ATTR_BITS ) && ( a & CV_DETAIL ) );
}

/* OPEN_CONTENTS: a format (CV_ICON, CV_NAME, CV_NAME | CV_FLOW, with
 * CV_MINI), or CV_TEXT (with CV_FLOW) hiding the icons and keeping the
 * format; OPEN_TREE and OPEN_DETAILS: their attributes (round eight S3). */
SOM_Scope BOOL SOMLINK wpfo_wpSetFldrAttr( WPFolder *somSelf, ULONG Attr, ULONG ulView )
{
    WrpFolderLook *l;
    ULONG          fmt = Attr & ( ICON_FORMAT_BITS | CV_TEXT );
    BOOL           text = ( fmt & CV_TEXT ) != 0;
    if( ulView == OPEN_TREE || ulView == OPEN_DETAILS ) {
        if( !( ulView == OPEN_TREE ? valid_tree_attr( Attr ) : valid_details_attr( Attr ) ) || !( l = look_of( somSelf ) ) )
            return( FALSE );
        DosEnterCritSec();
        if( ulView == OPEN_TREE ) l->tree_attr = Attr;
        else l->details_attr = Attr;
        DosExitCritSec();
        restyle_views( somSelf );
        _wpSaveDeferred( somSelf );
        return( TRUE );
    }
    if( ulView != OPEN_CONTENTS || ( text ? ( fmt & ~(ULONG)( CV_TEXT | CV_FLOW ) ) != 0 : !valid_format( fmt ) )
        || !( l = look_of( somSelf ) ) )
        return( FALSE );
    DosEnterCritSec();
    if( !text ) l->attr = fmt;
    else if( fmt & CV_FLOW ) l->attr = CV_NAME | CV_FLOW | ( l->attr & CV_MINI );
    else if( l->attr & CV_FLOW ) l->attr = CV_NAME | ( l->attr & CV_MINI );
    l->hidden = text;
    DosExitCritSec();
    restyle_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

SOM_Scope void SOMLINK wpfo_wpQueryFldrBackground( WPFolder *somSelf, PVOID ppszImageFileName, PULONG pulImageMode,
                                                   PULONG pulScaleFactor, PULONG pulBackgroundType, PLONG plBackgroundColor )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    WrpFolderLook l;
    read_look( somSelf, &l );
    /* The name is the folder's own (it lives as long as the folder). */
    if( ppszImageFileName ) *(PSZ *)ppszImageFileName = _look && l.image[0] ? ( (WrpFolderLook *)_look )->image : NULL;
    if( pulImageMode ) *pulImageMode = l.mode;
    if( pulScaleFactor ) *pulScaleFactor = l.scale;
    if( pulBackgroundType ) *pulBackgroundType = l.type;
    if( plBackgroundColor ) *plBackgroundColor = l.color;
}

SOM_Scope void SOMLINK wpfo_wpSetFldrBackground( WPFolder *somSelf, PSZ pszImageFileName, ULONG ulImageMode,
                                                 ULONG ulScaleFactor, ULONG ulBackgroundType, LONG lBackgroundColor )
{
    WrpFolderLook *l = look_of( somSelf );
    const char    *image = pszImageFileName && strlen( pszImageFileName ) < CCHMAXPATH ? pszImageFileName : "";
    if( !l ) return;
    DosEnterCritSec();
    strcpy( l->image, image );
    l->mode = ulImageMode <= BACKGROUND_SCALED_IMAGE ? ulImageMode : BACKGROUND_NORMAL_IMAGE;
    l->scale = ulScaleFactor < 1 ? 1 : ulScaleFactor > BG_SCALE_MAX ? BG_SCALE_MAX : ulScaleFactor;
    l->type = ulBackgroundType == BACKGROUND_IMAGE ? BACKGROUND_IMAGE : BACKGROUND_COLOR_ONLY;
    l->color = lBackgroundColor == USE_GLOBAL_COLOR ? USE_GLOBAL_COLOR : lBackgroundColor & RGB_BITS;
    DosExitCritSec();
    restyle_views( somSelf );
    _wpSaveDeferred( somSelf );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderView1Page( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_VIEW ) );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderIncludePage( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_INCLUDE ) );
}

/* The tree view's and the details view's View pages (round eight S3;
 * the Reference names them View 2 and View 3, Warpine's reading). */
SOM_Scope ULONG SOMLINK wpfo_wpAddFolderView2Page( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_VIEW2 ) );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderView3Page( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_VIEW3 ) );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderMenu2Page( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( (WPObject *)somSelf, hwndNotebook, WRP_PAGE_FOLDERMENU ) );
}

SOM_Scope ULONG SOMLINK wpfo_wpAddFolderBackgroundPage( WPFolder *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_BACKGROUND ) );
}

void wrp_wps_folder_include( void *folder, char *out, ULONG cb )
{
    WrpFolderLook l;
    read_look( (WPFolder *)folder, &l );
    if( cb ) snprintf( out, cb, "%s", l.include );
}

BOOL wrp_wps_set_folder_include( void *folder, const char *patterns )
{
    WPFolder      *somSelf = (WPFolder *)folder;
    WrpFolderLook *l;
    if( !patterns || strlen( patterns ) >= CCHMAXPATH || !( l = look_of( somSelf ) ) ) return( FALSE );
    DosEnterCritSec();
    strcpy( l->include, patterns );
    DosExitCritSec();
    refresh_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

void wrp_wps_folder_criteria( void *folder, char *out, ULONG cb )
{
    WrpFolderLook l;
    read_look( (WPFolder *)folder, &l );
    if( cb ) snprintf( out, cb, "%s", l.criteria );
}

/* The folder's Include criteria (FALSE, unchanged, for text that is not
 * criteria; "" for none). */
BOOL wrp_wps_set_folder_criteria( void *folder, const char *text )
{
    WPFolder      *somSelf = (WPFolder *)folder;
    WrpFolderLook *l;
    const SortTable *t = sort_table_of( (SOMClass *)_wpQueryFldrDetailsClass( somSelf ) );
    if( !text || strlen( text ) >= CCHMAXPATH || !t || parse_criteria( t, text, NULL, 0 ) < 0 || !( l = look_of( somSelf ) ) )
        return( FALSE );
    DosEnterCritSec();
    strcpy( l->criteria, text );
    DosExitCritSec();
    refresh_views( somSelf );
    _wpSaveDeferred( somSelf );
    return( TRUE );
}

/* -- Setup and state -- */

/* ICONVIEW=s1,s2,... (GRIDDED / NONGRID, FLOWED / NONFLOWED, MINI /
 * NORMAL / INVISIBLE), TREEVIEW= (LINES / NOLINES, MINI / NORMAL /
 * INVISIBLE), DETAILSVIEW= (MINI / NORMAL), ICONFONT= / TREEFONT= /
 * DETAILSFONT= (points.face) and BACKGROUND=N,M,S,B,C. */
static void look_setup( WPFolder *somSelf, PSZ setup )
{
    static const struct { PSZ key; ULONG view; } fonts[3] = {
        { "ICONFONT", OPEN_CONTENTS }, { "TREEFONT", OPEN_TREE }, { "DETAILSFONT", OPEN_DETAILS },
    };
    char          value[CCHMAXPATH + 64], *f[5], *t;
    ULONG         cb = sizeof( value ), n, attr;
    WrpFolderLook now;
    if( _wpScanSetupString( somSelf, setup, "ICONVIEW", value, &cb ) ) {
        BOOL hidden;
        read_look( somSelf, &now );
        attr = now.attr;
        hidden = now.hidden;
        for( t = value; t; ) {
            char *end = strchr( t, ',' ), *next = end ? end + 1 : NULL;
            if( end ) *end = '\0';
            while( *t == ' ' ) t++;
            if( !stricmp( t, "GRIDDED" ) || !stricmp( t, "NONGRID" ) ) attr = CV_ICON | ( attr & CV_MINI );
            else if( !stricmp( t, "FLOWED" ) ) attr = CV_NAME | CV_FLOW | ( attr & CV_MINI );
            else if( !stricmp( t, "NONFLOWED" ) ) attr = CV_NAME | ( attr & CV_MINI );
            else if( !stricmp( t, "MINI" ) ) { attr |= CV_MINI; hidden = FALSE; }
            else if( !stricmp( t, "NORMAL" ) ) { attr &= ~(ULONG)CV_MINI; hidden = FALSE; }
            else if( !stricmp( t, "INVISIBLE" ) ) hidden = TRUE;
            t = next;
        }
        _wpSetFldrAttr( somSelf, attr, OPEN_CONTENTS );
        if( hidden ) _wpSetFldrAttr( somSelf, CV_TEXT | ( attr & CV_FLOW ), OPEN_CONTENTS );
    }
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, setup, "TREEVIEW", value, &cb ) ) {
        attr = _wpQueryFldrAttr( somSelf, OPEN_TREE );
        for( t = value; t; ) {
            char *end = strchr( t, ',' ), *next = end ? end + 1 : NULL;
            if( end ) *end = '\0';
            while( *t == ' ' ) t++;
            if( !stricmp( t, "LINES" ) ) attr |= CA_TREELINE;
            else if( !stricmp( t, "NOLINES" ) ) attr &= ~(ULONG)CA_TREELINE;
            else if( !stricmp( t, "MINI" ) ) attr = ( attr & ~(ULONG)CV_TEXT ) | CV_ICON | CV_MINI;
            else if( !stricmp( t, "NORMAL" ) ) attr = ( attr & ~(ULONG)( CV_TEXT | CV_MINI ) ) | CV_ICON;
            else if( !stricmp( t, "INVISIBLE" ) ) attr = ( attr & ~(ULONG)( CV_ICON | CV_MINI ) ) | CV_TEXT;
            t = next;
        }
        _wpSetFldrAttr( somSelf, attr, OPEN_TREE );
    }
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, setup, "DETAILSVIEW", value, &cb ) ) {
        attr = _wpQueryFldrAttr( somSelf, OPEN_DETAILS );
        if( !stricmp( value, "MINI" ) ) attr |= CV_MINI;
        else if( !stricmp( value, "NORMAL" ) ) attr &= ~(ULONG)CV_MINI;
        _wpSetFldrAttr( somSelf, attr, OPEN_DETAILS );
    }
    for( n = 0; n < 3; n++ ) {
        cb = sizeof( value );
        if( _wpScanSetupString( somSelf, setup, fonts[n].key, value, &cb ) ) wrp_wps_set_folder_font( somSelf, fonts[n].view, value );
    }
    cb = sizeof( value );
    if( _wpScanSetupString( somSelf, setup, "BACKGROUND", value, &cb ) ) {
        WrpFolderLook l;
        unsigned      rgb[3];
        PSZ           image;
        read_look( somSelf, &l );
        /* Fields may be empty: split by hand, not by strtok. */
        for( n = 0, t = value; n < 5; n++ ) {
            f[n] = t;
            if( t && ( t = strchr( t, ',' ) ) != NULL ) *t++ = '\0';
        }
        image = f[0] && f[0][0] && stricmp( f[0], "(none)" ) != 0 ? f[0] : NULL;
        /* "?:\" names the boot drive. */
        if( image && image[0] == '?' && image[1] == ':' ) image[0] = 'C';
        if( f[1] && f[1][0] ) {
            char m = (char)( f[1][0] & ~0x20 );
            l.mode = m == 'T' ? BACKGROUND_TILED_IMAGE : m == 'S' ? BACKGROUND_SCALED_IMAGE : BACKGROUND_NORMAL_IMAGE;
        }
        if( f[2] && f[2][0] >= '0' && f[2][0] <= '9' ) l.scale = (ULONG)atol( f[2] );
        if( f[3] && f[3][0] ) l.type = ( f[3][0] & ~0x20 ) == 'I' ? BACKGROUND_IMAGE : BACKGROUND_COLOR_ONLY;
        if( f[4] && f[4][0] ) {
            if( sscanf( f[4], "%u %u %u", &rgb[0], &rgb[1], &rgb[2] ) == 3 && rgb[0] < 256 && rgb[1] < 256 && rgb[2] < 256 )
                l.color = (LONG)( ( rgb[0] << 16 ) | ( rgb[1] << 8 ) | rgb[2] );
        } else if( f[4] ) {
            l.color = USE_GLOBAL_COLOR;
        }
        _wpSetFldrBackground( somSelf, image, l.mode, l.scale, l.type, l.color );
    }
}

static BOOL save_look( WPFolder *somSelf )
{
    WrpFolderLook l;
    read_look( somSelf, &l );
    return( _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_ICONATTR, l.attr )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_INCLUDE, l.include )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_BGIMAGE, l.image )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_BGMODE, l.mode )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_BGSCALE, l.scale )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_BGTYPE, l.type )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_BGCOLOR, (ULONG)l.color )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_CRITERIA, l.criteria )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_ICONHIDDEN, l.hidden )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_TREEATTR, l.tree_attr )
            && _wpSaveLong( somSelf, FLDR_CLASS, FLDR_KEY_DETAILSATTR, l.details_attr )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_FONT, l.font[0] )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_FONT + 1, l.font[1] )
            && _wpSaveString( somSelf, FLDR_CLASS, FLDR_KEY_FONT + 2, l.font[2] ) );
}

/* What save_look kept, each value checked (the EA is the directory's,
 * which anything may write): one out of range is left at its default. */
static void restore_look( WPFolder *somSelf )
{
    WrpFolderLook *l, got;
    ULONG          v, cb, n;
    BOOL           any = FALSE;
    got = default_look;
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_ICONATTR, &v ) && valid_format( v ) ) { got.attr = v; any = TRUE; }
    cb = sizeof( got.include );
    if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_INCLUDE, got.include, &cb ) ) any = TRUE;
    else got.include[0] = '\0';
    cb = sizeof( got.image );
    if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_BGIMAGE, got.image, &cb ) ) any = TRUE;
    else got.image[0] = '\0';
    got.include[sizeof( got.include ) - 1] = got.image[sizeof( got.image ) - 1] = '\0';
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_BGMODE, &v ) && v <= BACKGROUND_SCALED_IMAGE ) { got.mode = v; any = TRUE; }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_BGSCALE, &v ) && v >= 1 && v <= BG_SCALE_MAX ) { got.scale = v; any = TRUE; }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_BGTYPE, &v ) && v <= BACKGROUND_IMAGE ) { got.type = v; any = TRUE; }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_BGCOLOR, &v )
        && ( (LONG)v == USE_GLOBAL_COLOR || ( v & ~(ULONG)RGB_BITS ) == 0 ) ) { got.color = (LONG)v; any = TRUE; }
    cb = sizeof( got.criteria );
    if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_CRITERIA, got.criteria, &cb ) ) {
        /* Text that is not criteria (for the details class it names, which
         * may change) filters nothing (meets_criteria). */
        got.criteria[sizeof( got.criteria ) - 1] = '\0';
        any = TRUE;
    } else {
        got.criteria[0] = '\0';
    }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_ICONHIDDEN, &v ) && v <= 1 ) { got.hidden = v != 0; any = TRUE; }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_TREEATTR, &v ) && valid_tree_attr( v ) ) { got.tree_attr = v; any = TRUE; }
    if( _wpRestoreLong( somSelf, FLDR_CLASS, FLDR_KEY_DETAILSATTR, &v ) && valid_details_attr( v ) ) { got.details_attr = v; any = TRUE; }
    for( n = 0; n < 3; n++ ) {
        cb = sizeof( got.font[n] );
        if( _wpRestoreString( somSelf, FLDR_CLASS, FLDR_KEY_FONT + n, got.font[n], &cb ) ) {
            got.font[n][sizeof( got.font[n] ) - 1] = '\0';
            if( valid_font( got.font[n] ) ) any = TRUE;
            else got.font[n][0] = '\0';
        } else {
            got.font[n][0] = '\0';
        }
    }
    if( !any || !( l = look_of( somSelf ) ) ) return;
    DosEnterCritSec();
    *l = got;
    DosExitCritSec();
}
