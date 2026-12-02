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
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#define INCL_DOSERRORS
#include <os2.h>
#include <stddef.h>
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

static WrpFolderItem *find_item( WPFolderData *somThis, WPObject *obj )
{
    WrpFolderItem *i;
    for( i = (WrpFolderItem *)_first; i; i = i->next ) if( i->obj == obj ) return( i );
    return( 0 );
}

static BOOL add_item( WPFolderData *somThis, WPObject *obj, BOOL locked )
{
    WrpFolderItem *i;
    if( !obj || find_item( somThis, obj ) ) return( FALSE );
    if( !( i = (WrpFolderItem *)SOMMalloc( sizeof( *i ) ) ) ) return( FALSE );
    i->obj = obj;
    i->locked = locked;
    i->next = 0;
    i->prev = (WrpFolderItem *)_last;
    if( _last ) ( (WrpFolderItem *)_last )->next = i;
    else _first = i;
    _last = i;
    return( TRUE );
}

static void drop_item( WPFolderData *somThis, WrpFolderItem *i )
{
    if( i->prev ) i->prev->next = i->next;
    else _first = i->next;
    if( i->next ) i->next->prev = i->prev;
    else _last = i->prev;
    if( i->locked ) _wpUnlockObject( i->obj );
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
    WPFolderData *somThis = WPFolderGetData( somSelf );
    WPObject     *obj;
    if( ( (struct populating *)arg )->folders_only && !directory ) return;
    /* The object comes locked; one already listed keeps its one lock. */
    if( !( obj = _wpclsQueryObjectFromPath( _WPFileSystem, (PSZ)path ) ) ) return;
    if( !add_item( somThis, obj, TRUE ) ) _wpUnlockObject( obj );
}

SOM_Scope BOOL SOMLINK wpfo_wpPopulate( WPFolder *somSelf, ULONG ulReserved, PSZ pszPath, BOOL fFoldersOnly )
{
    WPFolderData     *somThis = WPFolderGetData( somSelf );
    struct populating p;
    (void)ulReserved;
    (void)pszPath;
    if( _flags & FOI_POPULATEDWITHALL ) return( TRUE );
    if( fFoldersOnly && ( _flags & FOI_POPULATEDWITHFOLDERS ) ) return( TRUE );
    p.folders_only = fFoldersOnly;
    each_entry( somSelf, populate_one, &p );
    _flags |= fFoldersOnly ? FOI_POPULATEDWITHFOLDERS : ( FOI_POPULATEDWITHALL | FOI_POPULATEDWITHFOLDERS );
    return( TRUE );
}

SOM_Scope WPObject *SOMLINK wpfo_wpQueryContent( WPFolder *somSelf, WPObject *Object, ULONG ulOption )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i;
    switch( ulOption ) {
    case QC_FIRST: return( _first ? ( (WrpFolderItem *)_first )->obj : 0 );
    case QC_LAST:  return( _last ? ( (WrpFolderItem *)_last )->obj : 0 );
    case QC_NEXT:  return( ( i = find_item( somThis, Object ) ) && i->next ? i->next->obj : 0 );
    default:       return( 0 );
    }
}

SOM_Scope BOOL SOMLINK wpfo_wpAddToContent( WPFolder *somSelf, WPObject *Object )
{
    return( add_item( WPFolderGetData( somSelf ), Object, FALSE ) );
}

SOM_Scope BOOL SOMLINK wpfo_wpDeleteFromContent( WPFolder *somSelf, WPObject *Object )
{
    WPFolderData  *somThis = WPFolderGetData( somSelf );
    WrpFolderItem *i = find_item( somThis, Object );
    if( !i ) return( FALSE );
    drop_item( somThis, i );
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
    for( i = (WrpFolderItem *)_first; i; i = i->next ) count++;
    if( !count ) return( OK_DELETE );
    if( !( objs = (WPObject **)SOMMalloc( count * sizeof( *objs ) ) ) ) return( NO_DELETE );
    for( k = 0, i = (WrpFolderItem *)_first; i; i = i->next ) objs[k++] = i->obj;
    for( k = 0; k < count; k++ ) {
        /* Deleting takes the object out of this list. */
        if( _wpDelete( objs[k], fConfirmations ) != OK_DELETE ) rc = NO_DELETE;
    }
    SOMFree( objs );
    return( rc );
}

SOM_Scope ULONG SOMLINK wpfo_wpQueryFldrFlags( WPFolder *somSelf )
{
    return( WPFolderGetData( somSelf )->flags );
}

/* The list let go; its objects stay awake (those wpPopulate locked are
 * unlocked). */
SOM_Scope void SOMLINK wpfo_wpUnInitData( WPFolder *somSelf )
{
    WPFolderData *somThis = WPFolderGetData( somSelf );
    while( _first ) drop_item( somThis, (WrpFolderItem *)_first );
    _flags = 0;
    _wpFreeIconPosData( somSelf );
    WPFolder_parent_WPFileSystem_wpUnInitData( somSelf );
}

/* The contents first, then the directory. */
SOM_Scope BOOL SOMLINK wpfo_wpFree( WPFolder *somSelf )
{
    if( _wpDeleteContents( somSelf, 0 ) != OK_DELETE ) return( FALSE );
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

static MRESULT EXPENTRY folder_view_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    WPFolder *folder = (WPFolder *)WinQueryWindowULong( hwnd, QW_FOLDER );
    switch( msg ) {
    case WM_SIZE:
        WinSetWindowPos( view_cnr( hwnd ), HWND_TOP, 0, 0, SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ), SWP_MOVE | SWP_SIZE );
        return( 0 );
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
        if( SHORT2FROMMP( mp1 ) == CN_CONTEXTMENU ) {
            PMINIRECORDCORE rec = (PMINIRECORDCORE)mp2;
            WPObject       *obj = rec ? (WPObject *)OBJECT_FROM_PREC( rec ) : (WPObject *)folder;
            POINTL          at;
            WinQueryPointerPos( HWND_DESKTOP, &at );
            WinMapWindowPoints( HWND_DESKTOP, hwnd, &at, 1 );
            WinSetWindowULong( hwnd, QW_MENU_OBJ, (ULONG)obj );
            /* The view's background: the folder's open-view menu. */
            if( obj ) _wpDisplayMenu( obj, hwnd, hwnd, &at, rec ? MENU_OBJECTPOPUP : MENU_OPENVIEWPOPUP, 0 );
            return( 0 );
        }
        break;
    case WM_COMMAND: {
        WPObject *obj = (WPObject *)WinQueryWindowULong( hwnd, QW_MENU_OBJ );
        WinSetWindowULong( hwnd, QW_MENU_OBJ, 0 );
        if( obj ) _wpMenuItemSelected( obj, WinQueryWindow( hwnd, QW_PARENT ), SHORT1FROMMP( mp1 ) );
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
        WinDestroyWindow( frame );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The most classes a details class is below WPObject, its own included. */
#define MAX_CLASS_DEPTH 16

/* The details view's columns: those of the folder's details class (its
 * files', WPFileSystem) and its parents (wpclsQueryDetailsInfo), each
 * class's fields placed after its parents' data in the records' details
 * data (WRP_WPS_DETAILS_OFFSET). */
static void details_columns( HWND cnr )
{
    SOMClass       *cls = _WPFileSystem, *chain[MAX_CLASS_DEPTH], *c;
    ULONG           counts[MAX_CLASS_DEPTH], sizes[MAX_CLASS_DEPTH], total = 0, n, k;
    PCLASSFIELDINFO head = NULL, cf;
    PFIELDINFO      fi, f;
    FIELDINFOINSERT fii;
    int             depth = 0, i;
    /* The classes from the details class up to WPObject; then, from
     * WPObject down, how many columns and bytes each brings the total to. */
    for( c = cls; c && depth < MAX_CLASS_DEPTH; c = _somGetParent( c ) ) {
        chain[depth++] = c;
        if( c == _WPObject ) break;
    }
    for( i = depth - 1; i >= 0; i-- ) {
        sizes[i] = 0;
        counts[i] = _wpclsQueryDetailsInfo( (M_WPObject *)chain[i], NULL, &sizes[i] );
    }
    n = _wpclsQueryDetailsInfo( (M_WPObject *)cls, &head, &total );
    if( !n || total > WRP_WPS_DETAILS_MAX ) return;
    if( !( fi = (PFIELDINFO)WinSendMsg( cnr, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT( n ), 0 ) ) ) return;
    for( k = 0, cf = head, f = fi; k < n && cf && f; k++, cf = cf->pNextFieldInfo, f = f->pNextFieldInfo ) {
        /* The class this column is of: the first (from WPObject) whose
         * count passes it; its data starts after its parent's. */
        ULONG base = 0;
        for( i = depth - 1; i >= 0; i-- ) {
            if( k < counts[i] ) break;
            base = sizes[i];
        }
        f->flData = cf->flData;
        f->flTitle = cf->flTitle;
        f->pTitleData = cf->pTitleData;
        f->cxWidth = cf->cxWidth;
        f->offStruct = (ULONG)WRP_WPS_DETAILS_OFFSET + base + cf->offFieldData;
    }
    memset( &fii, 0, sizeof( fii ) );
    fii.cb = sizeof( fii );
    fii.pFieldInfoOrder = (PFIELDINFO)CMA_END;
    fii.cFieldInfoInsert = (USHORT)n;
    fii.fInvalidateFieldInfo = TRUE;
    WinSendMsg( cnr, CM_INSERTDETAILFIELDINFO, MPFROMP( fi ), MPFROMP( &fii ) );
}

/* The icon view's records moved to their saved positions (.ICONPOS), or
 * to where their ICONPOS= setup put them (percent of the view). */
static void place_icons( WPFolder *somSelf, HWND cnr )
{
    PMINIRECORDCORE rec;
    RECTL           r;
    char            id[CCHMAXSTRING];
    _wpInitIconPosData( somSelf );
    WinQueryWindowRect( cnr, &r );
    for( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
         rec && rec != (PMINIRECORDCORE)-1;
         rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        WPObject *obj = (WPObject *)OBJECT_FROM_PREC( rec );
        POINTL    at;
        LONG      px, py;
        if( obj && _wpIdentify( obj, id ) && _wpQueryIconPosition( somSelf, id, &at, NULL ) ) rec->ptlIcon = at;
        else if( obj && wrp_wps_initial_icon_pos( obj, &px, &py ) ) {
            rec->ptlIcon.x = ( r.xRight - r.xLeft ) * px / 100;
            rec->ptlIcon.y = ( r.yTop - r.yBottom ) * py / 100;
        }
    }
    _wpFreeIconPosData( somSelf );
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

/* Records sorted by their text, case-insensitive (CNRINFO.pSortRecord, so
 * records inserted later keep the order). TODO(unverified): the order is
 * Warpine's own. */
static SHORT EXPENTRY by_title( PMINIRECORDCORE a, PMINIRECORDCORE b, PVOID storage )
{
    const char *x = a && a->pszIcon ? a->pszIcon : "", *y = b && b->pszIcon ? b->pszIcon : "";
    (void)storage;
    for( ;; x++, y++ ) {
        char cx = *x, cy = *y;
        if( cx >= 'a' && cx <= 'z' ) cx = (char)( cx - 32 );
        if( cy >= 'a' && cy <= 'z' ) cy = (char)( cy - 32 );
        if( cx != cy || !cx ) return( (SHORT)( (unsigned char)cx - (unsigned char)cy ) );
    }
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
        rec = _wpCnrInsertObject( obj, cnr, NULL, NULL, NULL );
        if( tree && rec ) wrp_wps_tree_children( cnr, rec );
    }
    if( view == OPEN_CONTENTS ) {
        WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 );
        place_icons( somSelf, cnr );
    }
}

SOM_Scope HWND SOMLINK wpfo_wpOpen( WPFolder *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    ULONG     fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX | FCF_SHELLPOSITION | FCF_TASKLIST;
    ULONG     attr;
    HWND      frame, client, cnr;
    RECTL     r;
    CNRINFO   ci;
    PUSEITEM  u;
    PVIEWITEM v;
    PSZ       name;
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    switch( ulView ) {
    case OPEN_CONTENTS: attr = CV_ICON; name = "Icon View"; break;
    case OPEN_TREE:     attr = CV_TREE | CV_ICON | CA_TREELINE; name = "Tree View"; break;
    case OPEN_DETAILS:  attr = CV_DETAIL | CA_DETAILSVIEWTITLES; name = "Details View"; break;
    default:            return( WPFolder_parent_WPFileSystem_wpOpen( somSelf, hwndCnr, ulView, param ) );
    }
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), FOLDER_VIEW_CLASS, folder_view_proc, CS_SIZEREDRAW,
                      FOLDER_VIEW_WORDS );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, FOLDER_VIEW_CLASS, "", 0, NULLHANDLE, 0, &client );
    if( !frame ) return( NULLHANDLE );
    WinSetWindowULong( client, QW_FOLDER, (ULONG)somSelf );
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
    ci.pSortRecord = (PVOID)by_title;
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR | CMA_PSORTRECORD ) );
    if( ulView == OPEN_DETAILS ) details_columns( cnr );
    fill_view( somSelf, cnr, ulView );
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = ulView;
    v->handle = frame;
    v->hwndCnr = cnr;
    _wpAddToObjUseList( somSelf, u );
    _wpRegisterView( somSelf, frame, name );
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
    _flags = 0;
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
SOM_Scope BOOL SOMLINK wpfo_wpMenuItemSelected( WPFolder *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    HWND            cnr;
    PMINIRECORDCORE r;
    switch( ulMenuId ) {
    case WPMENUID_ICON:    return( _wpViewObject( somSelf, NULLHANDLE, OPEN_CONTENTS, 0 ) != NULLHANDLE );
    case WPMENUID_TREE:    return( _wpViewObject( somSelf, NULLHANDLE, OPEN_TREE, 0 ) != NULLHANDLE );
    case WPMENUID_DETAILS: return( _wpViewObject( somSelf, NULLHANDLE, OPEN_DETAILS, 0 ) != NULLHANDLE );
    case WPMENUID_REFRESH:
        refresh_views( somSelf );
        return( TRUE );
    case WPMENUID_ARRANGE:
    case WPMENUID_SORT:
    case WPMENUID_SELALL:
    case WPMENUID_DESELALL:
        if( !( cnr = menu_cnr( somSelf, hwndFrame ) ) ) return( FALSE );
        if( ulMenuId == WPMENUID_ARRANGE ) return( (BOOL)WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 ) );
        if( ulMenuId == WPMENUID_SORT ) return( (BOOL)WinSendMsg( cnr, CM_SORTRECORD, MPFROMP( by_title ), 0 ) );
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
