/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wptrash.c - WPTrashBin: the Trash Bin (<WP_TRASH>, ADR-0192), and the
 * moves into and out of it that the objects' menus make.
 *
 * - Each drive keeps what is deleted from it in a hidden folder at its
 *   root, "X:\Trash Bin" (Warpine's own name). A file or directory is
 *   renamed into it, never copied, under a name free there and where it
 *   came from, and keeps where it came from in its EA
 *   WARPINE.TRASHORIGIN ("<path>" NUL "<time>"). An abstract object
 *   (program, shadow, note) is moved into drive C:'s Trash Bin, its
 *   origin folder's handle kept in the user profile (WrpWPS:Trash).
 * - The Trash Bin object is drive C:'s folder; populated, it also lists
 *   every other drive's. Restore puts an object back where it came from
 *   (its folder made again when gone, a taken name numbered). Deleting
 *   inside it, or Empty Trash Bin, deletes for good, after a
 *   confirmation naming what goes.
 * The code is Warpine's own (unverified, ADR-0192).
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#define INCL_DOSMISC
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <ctype.h>
#include <stdlib.h>
#include <time.h>
#include "wptrash.ih"
#include "wpsint.h"

#define TRASH_DIR    "Trash Bin"
#define ORIGIN_EA    "WARPINE.TRASHORIGIN"
#define TRASH_APP    "WrpWPS:Trash"
#define MAX_NUMBERED 999
/* The trash records' keys, read at once. */
#define KEYS_BYTES   65536

/* "X:\Trash Bin" for drive letter `d`. */
static void trash_dir_of( char d, char *out, size_t cb )
{
    snprintf( out, cb, "%c:\\" TRASH_DIR, d );
}

/* Whether `path` lies in a drive's Trash Bin ("X:\Trash Bin\..."). */
static BOOL in_trash_path( const char *path )
{
    size_t n = strlen( TRASH_DIR );
    return( path && path[0] && path[1] == ':' && path[2] == '\\' && strnicmp( path + 3, TRASH_DIR, n ) == 0
            && path[3 + n] == '\\' );
}

/* The Trash Bin object while it is awake: it lists other drives' trash
 * too, so an object leaving one of those (moved, restored, freed) is
 * taken out of its list as well (wrp_wps_trash_forget). */
static WPTrashBin *the_bin;

void wrp_wps_trash_forget( WPObject *obj )
{
    WPObject *bin = 0;
    /* the_bin is set and cleared by other threads too (ADR-0191 rule 8):
     * read and locked in the critical section, its method called after
     * (a subclass's override may wait on another thread, which the
     * critical section would hold; code review 2026-12-12). */
    DosEnterCritSec();
    if( the_bin && obj && obj != (WPObject *)the_bin ) {
        bin = (WPObject *)the_bin;
        /* A bin another thread is freeing is left alone. */
        if( !wrp_wps_lock_live_locked( bin ) ) bin = 0;
    }
    DosExitCritSec();
    if( !bin ) return;
    _wpDeleteFromContent( (WPFolder *)bin, obj );
    _wpUnlockObject( bin );
}

/* Whether a stored origin "X:\..." is a path on drive `d`, with no "."
 * or ".." parts (stored data is untrusted: ADR-0191). */
static BOOL sound_origin( const char *path, char d )
{
    const char *q;
    if( toupper( (unsigned char)path[0] ) != toupper( (unsigned char)d ) || path[1] != ':' || path[2] != '\\' || !path[3] )
        return( FALSE );
    for( q = path + 3; *q; ) {
        size_t n = strcspn( q, "\\" );
        if( n == 0 || ( n == 1 && q[0] == '.' ) || ( n == 2 && q[0] == '.' && q[1] == '.' ) ) return( FALSE );
        q += n;
        if( *q == '\\' && !*++q ) return( FALSE );
    }
    return( TRUE );
}

static BOOL exists( const char *path )
{
    FILESTATUS3 st;
    return( DosQueryPathInfo( (PSZ)path, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
}

/* The drive's Trash Bin folder, made (hidden) when missing; locked. */
static WPFolder *trash_folder_of( char d )
{
    char        dir[CCHMAXPATH];
    FILESTATUS3 st;
    trash_dir_of( d, dir, sizeof( dir ) );
    if( d == 'C' || d == 'c' ) {
        /* Drive C:'s is the Trash Bin object itself. */
        WPFolder *f = (WPFolder *)wrp_wps_make_system_folder( "<WP_TRASH>" );
        if( f ) _wpLockObject( f );
        return( f );
    }
    if( !exists( dir ) && DosCreateDir( dir, NULL ) != NO_ERROR ) return( NULL );
    if( DosQueryPathInfo( dir, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR && !( st.attrFile & FILE_HIDDEN ) ) {
        st.attrFile |= FILE_HIDDEN;
        DosSetPathInfo( dir, FIL_STANDARD, &st, sizeof( st ), 0 );
    }
    return( (WPFolder *)_wpclsQueryObjectFromPath( _WPFileSystem, dir ) );
}

/* `name` made free in both directories: "name", "name (2)", … — in `dir2`,
 * where the object itself is, its own name `name` counts as free. */
static BOOL free_name( const char *dir1, const char *dir2, const char *name, char *out, size_t cb )
{
    const char *dot = strrchr( name, '.' );
    size_t      stem = dot && dot != name ? (size_t)( dot - name ) : strlen( name );
    int         i;
    for( i = 1; i <= MAX_NUMBERED; i++ ) {
        char a[CCHMAXPATH], b[CCHMAXPATH];
        if( i == 1 ) snprintf( out, cb, "%s", name );
        else snprintf( out, cb, "%.*s (%d)%s", (int)stem, name, i, dot && dot != name ? dot : "" );
        snprintf( a, sizeof( a ), "%s\\%s", dir1, out );
        snprintf( b, sizeof( b ), "%s\\%s", dir2, out );
        if( !exists( a ) && ( i == 1 || !exists( b ) ) ) return( TRUE );
    }
    return( FALSE );
}

/* The last part of a path. */
static const char *last_name_of( const char *path )
{
    const char *p = strrchr( path, '\\' );
    return( p ? p + 1 : path );
}

static void handle_key( HOBJECT h, char key[9] )
{
    snprintf( key, 9, "%08lX", (unsigned long)h );
}

BOOL wrp_wps_in_trash( WPObject *obj )
{
    char  path[CCHMAXPATH], key[9];
    ULONG cb = sizeof( path ), size = 0;
    if( _somIsA( obj, _WPTrashBin ) ) return( FALSE );
    if( _somIsA( obj, _WPFileSystem ) )
        return( _wpQueryRealName( (WPFileSystem *)obj, path, &cb, TRUE ) && in_trash_path( path ) );
    handle_key( _wpQueryHandle( obj ), key );
    /* A record and the Trash Bin as its folder: a record left behind by a
     * move out of it (a drag, a program's call) does not count. */
    return( PrfQueryProfileSize( HINI_USERPROFILE, TRASH_APP, key, &size ) && size > 0
            && _wpQueryFolder( obj ) && _somIsA( (WPObject *)_wpQueryFolder( obj ), _WPTrashBin ) );
}

/* A file or directory into its drive's Trash Bin. */
static BOOL trash_file( WPFileSystem *obj )
{
    char      path[CCHMAXPATH], dir[CCHMAXPATH], from[CCHMAXPATH], name[CCHMAXPATH], origin[CCHMAXPATH + 24];
    ULONG     cb = sizeof( path );
    char     *slash;
    WPFolder *trash;
    BOOL      ok;
    if( !_wpQueryRealName( obj, path, &cb, TRUE ) || in_trash_path( path ) || path[1] != ':' ) return( FALSE );
    if( !( trash = trash_folder_of( path[0] ) ) ) return( FALSE );
    trash_dir_of( path[0], dir, sizeof( dir ) );
    strcpy( from, path );
    if( !( slash = strrchr( from, '\\' ) ) ) { _wpUnlockObject( trash ); return( FALSE ); }
    *slash = '\0';
    if( !free_name( dir, from, slash + 1, name, sizeof( name ) ) ) { _wpUnlockObject( trash ); return( FALSE ); }
    /* Where it came from, then its new name, then the move. */
    {
        int n = snprintf( origin, sizeof( origin ), "%s", path );
        n += 1 + snprintf( origin + n + 1, sizeof( origin ) - (size_t)n - 1, "%lu", (unsigned long)time( NULL ) );
        wrp_wps_write_ea( path, ORIGIN_EA, origin, (ULONG)n + 1 );
    }
    {
        BOOL renamed = strcmp( name, slash + 1 ) != 0;
        if( renamed && !_wpSetRealName( obj, name ) ) ok = FALSE;
        else if( !( ok = _wpMoveObject( obj, trash ) ) ) {
            /* Left where it was, under its own name, with no origin. */
            char here[CCHMAXPATH];
            ULONG ch = sizeof( here );
            if( renamed ) _wpSetRealName( obj, slash + 1 );
            if( _wpQueryRealName( obj, here, &ch, TRUE ) ) wrp_wps_write_ea( here, ORIGIN_EA, 0, 0 );
        }
    }
    _wpUnlockObject( trash );
    return( ok );
}

/* An abstract object into drive C:'s Trash Bin, its folder kept. */
static BOOL trash_abstract( WPObject *obj )
{
    WPFolder *trash, *from = _wpQueryFolder( obj );
    HOBJECT   h = _wpQueryHandle( obj );
    ULONG     rec[2];
    char      key[9];
    BOOL      ok;
    if( !h || !( trash = trash_folder_of( 'C' ) ) ) return( FALSE );
    rec[0] = from ? _wpQueryHandle( (WPObject *)from ) : NULLHANDLE;
    rec[1] = (ULONG)time( NULL );
    handle_key( h, key );
    ok = PrfWriteProfileData( HINI_USERPROFILE, TRASH_APP, key, rec, sizeof( rec ) ) && _wpMoveObject( obj, trash );
    if( !ok ) PrfWriteProfileData( HINI_USERPROFILE, TRASH_APP, key, NULL, 0 );
    _wpUnlockObject( trash );
    return( ok );
}

BOOL wrp_wps_trash_object( WPObject *obj )
{
    if( !obj || wrp_wps_in_trash( obj ) || _somIsA( obj, _WPTrashBin ) ) return( FALSE );
    if( _wpQueryStyle( obj ) & ( OBJSTYLE_NODELETE | OBJSTYLE_NOMOVE ) ) return( FALSE );
    return( _somIsA( obj, _WPFileSystem ) ? trash_file( (WPFileSystem *)obj ) : trash_abstract( obj ) );
}

/* `dir` and its parents made when missing. */
static BOOL make_dirs( const char *dir )
{
    char  part[CCHMAXPATH];
    size_t i, n = strlen( dir );
    if( n >= sizeof( part ) ) return( FALSE );
    for( i = 3; i <= n; i++ ) {
        if( dir[i] != '\\' && dir[i] != '\0' ) continue;
        memcpy( part, dir, i );
        part[i] = '\0';
        if( !exists( part ) && DosCreateDir( part, NULL ) != NO_ERROR ) return( FALSE );
    }
    return( TRUE );
}

BOOL wrp_wps_restore_object( WPObject *obj )
{
    if( !obj || !wrp_wps_in_trash( obj ) ) return( FALSE );
    if( _somIsA( obj, _WPFileSystem ) ) {
        char           path[CCHMAXPATH], here[CCHMAXPATH], name[CCHMAXPATH], *slash;
        ULONG          cb = sizeof( here ), len = 0;
        unsigned char *v;
        WPFolder      *to;
        BOOL           ok;
        if( !_wpQueryRealName( (WPFileSystem *)obj, here, &cb, TRUE ) ) return( FALSE );
        if( !( v = wrp_wps_read_ea( here, ORIGIN_EA, &len ) ) ) return( FALSE );
        snprintf( path, sizeof( path ), "%.*s", (int)strnlen( (char *)v, len ), (char *)v );
        SOMFree( v );
        /* Back to where it came from on its own drive, and nowhere else. */
        if( !sound_origin( path, here[0] ) ) return( FALSE );
        if( !( slash = strrchr( path, '\\' ) ) || slash < path + 2 ) return( FALSE );
        *slash = '\0';
        if( !make_dirs( path[2] == '\0' ? "" : path ) && path[2] != '\0' ) return( FALSE );
        {
            char root[4] = { path[0], ':', '\\', '\0' };
            to = (WPFolder *)_wpclsQueryObjectFromPath( _WPFileSystem, path[2] == '\0' ? root : path );
        }
        if( !to ) return( FALSE );
        {
            char trash[CCHMAXPATH];
            trash_dir_of( here[0], trash, sizeof( trash ) );
            ok = free_name( path, trash, slash + 1, name, sizeof( name ) )
                 && ( strcmp( name, last_name_of( here ) ) == 0 || _wpSetRealName( (WPFileSystem *)obj, name ) )
                 && _wpMoveObject( obj, to );
        }
        _wpUnlockObject( (WPObject *)to );
        cb = sizeof( here );
        if( ok && _wpQueryRealName( (WPFileSystem *)obj, here, &cb, TRUE ) ) wrp_wps_write_ea( here, ORIGIN_EA, 0, 0 );
        return( ok );
    } else {
        char      key[9];
        ULONG     rec[2] = { 0, 0 }, size = sizeof( rec );
        WPObject *to = NULL;
        BOOL      ok;
        handle_key( _wpQueryHandle( obj ), key );
        if( !PrfQueryProfileData( HINI_USERPROFILE, TRASH_APP, key, rec, &size ) ) return( FALSE );
        if( rec[0] ) to = _wpclsQueryObject( _WPObject, rec[0] );
        /* Only into a folder (the record may name another object now). */
        if( to && ( !_somIsA( to, _WPFolder ) || _somIsA( to, _WPTrashBin ) ) ) { _wpUnlockObject( to ); to = NULL; }
        if( !to && ( to = wrp_wps_make_system_folder( "<WP_DESKTOP>" ) ) ) _wpLockObject( to );
        if( !to ) return( FALSE );
        ok = _wpMoveObject( obj, (WPFolder *)to );
        if( ok ) PrfWriteProfileData( HINI_USERPROFILE, TRASH_APP, key, NULL, 0 );
        _wpUnlockObject( to );
        return( ok );
    }
}

/* Delete for good, as the user asked inside the Trash Bin: an abstract
 * object's trash record goes with it. */
static BOOL delete_for_good( WPObject *obj )
{
    char key[9];
    BOOL abstract = !_somIsA( obj, _WPFileSystem );
    if( abstract ) handle_key( _wpQueryHandle( obj ), key );
    if( _wpDelete( obj, 0 ) != OK_DELETE ) return( FALSE );
    if( abstract ) PrfWriteProfileData( HINI_USERPROFILE, TRASH_APP, key, NULL, 0 );
    return( TRUE );
}

/* Object `serial` deleted after a message box, during which the shell's
 * pipe could free it (ADR-0191 rule 8): found again by its serial (an
 * object made since at its address is not it) and held locked while it
 * is deleted; `for_good` deletes it as from the Trash Bin. A deletion
 * refused gives the lock back (code review 2026-12-12: the pointer was
 * compared, and the lock let go before the deletion). */
static BOOL delete_again( ULONG serial, BOOL for_good )
{
    WPObject *obj = wrp_wps_lock_serial( serial );
    BOOL      done;
    if( !obj ) return( FALSE );
    done = for_good ? delete_for_good( obj ) : _wpDelete( obj, 0 ) == OK_DELETE;
    if( !done ) _wpUnlockObject( obj );
    return( done );
}

BOOL wrp_wps_delete_from_menu( WPObject *obj, HWND owner )
{
    char  text[2 * WP_MAX_TITLE + 256];
    ULONG serial = wrp_wps_serial( obj );
    /* The Trash Bin itself is not deleted from its menu. */
    if( _somIsA( obj, _WPTrashBin ) ) return( FALSE );
    if( !wrp_wps_in_trash( obj ) ) {
        /* Delete is a move into the Trash Bin (ADR-0192). An object with
         * nothing stored (no handle, or in no folder, as a transient one)
         * is deleted as before; anything else that cannot go there is
         * deleted for good only when the user says so, and never without
         * a window to ask on. */
        if( wrp_wps_trash_object( obj ) ) return( TRUE );
        if( !_wpQueryHandle( obj ) || !_wpQueryFolder( obj ) ) return( _wpDelete( obj, 0 ) == OK_DELETE );
        if( !owner ) return( FALSE );
        snprintf( text, sizeof( text ), TR( "\"%s\" cannot go to the Trash Bin. Delete it for good? It cannot be restored." ),
                  wrp_wps_shown_title( obj ) );
        if( WinMessageBox( HWND_DESKTOP, owner, text, TR( "Delete" ), 0, MB_YESNO | MB_DEFBUTTON2 | MB_WARNING | MB_MOVEABLE ) != MBID_YES )
            return( FALSE );
        /* While the box was up the shell's pipe may have freed it. */
        return( delete_again( serial, FALSE ) );
    }
    snprintf( text, sizeof( text ), TR( "Delete \"%s\" for good? It cannot be restored." ), wrp_wps_shown_title( obj ) );
    if( WinMessageBox( HWND_DESKTOP, owner, text, TR( "Delete" ), 0, MB_YESNO | MB_DEFBUTTON2 | MB_WARNING | MB_MOVEABLE ) != MBID_YES )
        return( FALSE );
    return( delete_again( serial, TRUE ) );
}

/* ---- WPTrashBin ---- */

SOM_Scope BOOL SOMLINK wptr_wpPopulate( WPTrashBin *somSelf, ULONG ulReserved, PSZ pszPath, BOOL fFoldersOnly )
{
    ULONG        current, map, d;
    char        *k, *keys;
    if( !WPTrashBin_parent_WPFolder_wpPopulate( somSelf, ulReserved, pszPath, fFoldersOnly ) ) return( FALSE );
    DosEnterCritSec();
    the_bin = somSelf;
    DosExitCritSec();
    if( fFoldersOnly ) return( TRUE );
    /* Every other drive's Trash Bin. */
    if( DosQueryCurrentDisk( &current, &map ) == NO_ERROR ) {
        for( d = 1; d <= LAST_DRIVE; d++ ) {
            char         dir[CCHMAXPATH], pattern[CCHMAXPATH];
            HDIR         h = HDIR_CREATE;
            FILEFINDBUF3 ff;
            ULONG        found = 1;
            if( d == 3 || !( map & ( 1UL << ( d - 1 ) ) ) ) continue;
            trash_dir_of( (char)( 'A' + d - 1 ), dir, sizeof( dir ) );
            snprintf( pattern, sizeof( pattern ), "%s\\*", dir );
            if( DosFindFirst( pattern, &h, FILE_DIRECTORY | FILE_HIDDEN | FILE_SYSTEM | FILE_READONLY | FILE_ARCHIVED,
                              &ff, sizeof( ff ), &found, FIL_STANDARD ) != NO_ERROR ) continue;
            do {
                char      path[CCHMAXPATH];
                WPObject *obj;
                if( strcmp( ff.achName, "." ) == 0 || strcmp( ff.achName, ".." ) == 0 ) continue;
                snprintf( path, sizeof( path ), "%s\\%s", dir, ff.achName );
                if( ( obj = _wpclsQueryObjectFromPath( _WPFileSystem, path ) ) != NULL )
                    wrp_wps_add_content_locked( somSelf, obj );
            } while( ( found = 1, DosFindNext( h, &ff, sizeof( ff ), &found ) == NO_ERROR ) );
            DosFindClose( h );
        }
    }
    /* The abstract objects in it: those its location records name are
     * listed by the folder's own populate; the trash records too, in case. */
    /* The keys' buffer is the call's own, not shared between threads
     * (ADR-0191 rule 8). */
    if( ( keys = (char *)SOMMalloc( KEYS_BYTES ) ) != NULL ) {
        ULONG n = PrfQueryProfileString( HINI_USERPROFILE, TRASH_APP, NULL, "", keys, KEYS_BYTES - 2 );
        keys[n] = keys[n + 1] = '\0';
        for( k = keys; *k; k += strlen( k ) + 1 ) {
            WPObject *obj = _wpclsQueryObject( _WPObject, strtoul( k, NULL, 16 ) );
            /* A record of an object no longer in it (moved out, gone): dropped. */
            if( !obj || _wpQueryFolder( obj ) != (WPFolder *)somSelf ) {
                if( obj ) _wpUnlockObject( obj );
                PrfWriteProfileData( HINI_USERPROFILE, TRASH_APP, k, NULL, 0 );
                continue;
            }
            wrp_wps_add_content_locked( somSelf, obj );
        }
        SOMFree( keys );
    }
    return( TRUE );
}

/* Anything but itself may be dropped on it: always a move into it, or
 * discarded by its source where that offers it (DRM_DISCARD). */
SOM_Scope MRESULT SOMLINK wptr_wpDragOver( WPTrashBin *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    USHORT i, n;
    (void)hwndCnr;
    if( !pdrgInfo || !( n = (USHORT)DrgQueryDragitemCount( pdrgInfo ) ) ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    for( i = 0; i < n; i++ ) {
        BOOL      awoken;
        WPObject *obj;
        if( DrgVerifyRMF( DrgQueryDragitemPtr( pdrgInfo, i ), "DRM_DISCARD", NULL ) ) continue;
        obj = wrp_wps_drag_object( pdrgInfo, DrgQueryDragitemPtr( pdrgInfo, i ), &awoken );
        /* Another process's object is never moved here: that process keeps
         * its own awake copy, whose next save would undo it (code review
         * 2026-12-16; as folders refuse its moves, wpfolder.c). */
        BOOL      no = !obj || obj == (WPObject *)somSelf || wrp_wps_in_trash( obj )
                       || wrp_wps_drag_is_foreign( pdrgInfo, DrgQueryDragitemPtr( pdrgInfo, i ) );
        if( obj && awoken ) _wpUnlockObject( obj );
        if( no ) return( MRFROM2SHORT( DOR_NODROP, DO_MOVE ) );
    }
    return( MRFROM2SHORT( DOR_DROP, DO_MOVE ) );
}

SOM_Scope MRESULT SOMLINK wptr_wpDrop( WPTrashBin *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    BOOL      awoken, ok;
    WPObject *obj;
    (void)somSelf; (void)hwndCnr;
    /* Asked once, for all of the drag's items. */
    if( pdrgItem && pdrgItem == DrgQueryDragitemPtr( pdrgInfo, 0 ) ) {
        ULONG who = wrp_wps_ask_to_discard( pdrgInfo );
        if( who != DRR_TARGET ) return( (MRESULT)( who == DRR_SOURCE ? RC_DROP_DROPCOMPLETE : RC_DROP_ERROR ) );
    }
    obj = wrp_wps_drag_object( pdrgInfo, pdrgItem, &awoken );
    if( !obj ) return( (MRESULT)RC_DROP_ERROR );
    ok = !wrp_wps_drag_is_foreign( pdrgInfo, pdrgItem ) && wrp_wps_trash_object( obj );
    if( awoken ) _wpUnlockObject( obj );
    return( (MRESULT)( ok ? RC_DROP_ITEMCOMPLETE : RC_DROP_ERROR ) );
}

/* Empty Trash Bin after Open. */
SOM_Scope BOOL SOMLINK wptr_wpModifyPopupMenu( WPTrashBin *somSelf, HWND hwndMenu, HWND hwndCnr, ULONG iPosition )
{
    MENUITEM mi;
    if( !WPTrashBin_parent_WPFolder_wpModifyPopupMenu( somSelf, hwndMenu, hwndCnr, iPosition ) ) return( FALSE );
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = (SHORT)SHORT1FROMMR( WinSendMsg( hwndMenu, MM_ITEMPOSITIONFROMID, MPFROM2SHORT( WPMENUID_OPEN, FALSE ), 0 ) ) + 1;
    mi.afStyle = MIS_TEXT;
    mi.id = WRP_WPS_MENUID_EMPTYTRASH;
    WinSendMsg( hwndMenu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Empty Trash Bin..." ) ) );
    return( TRUE );
}

ULONG wrp_wps_empty_trash( WPTrashBin *bin, HWND owner, BOOL ask )
{
    WPObject *o, **all;
    ULONG     n = 0, i, gone = 0;
    char      text[256];
    _wpPopulate( bin, 0, NULL, FALSE );
    /* Only what lies in a Trash Bin now: never an object that left it. */
    for( o = _wpQueryContent( bin, NULL, QC_FIRST ); o; o = _wpQueryContent( bin, o, QC_NEXT ) ) n += wrp_wps_in_trash( o );
    if( n == 0 ) return( 0 );
    snprintf( text, sizeof( text ), n == 1 ? TR( "Delete the %lu object in the Trash Bin for good?" )
                                         : TR( "Delete the %lu objects in the Trash Bin for good?" ), (unsigned long)n );
    if( ask && WinMessageBox( HWND_DESKTOP, owner, text, TR( "Empty Trash Bin" ), 0,
                              MB_YESNO | MB_DEFBUTTON2 | MB_WARNING | MB_MOVEABLE ) != MBID_YES ) return( 0 );
    if( !( all = (WPObject **)SOMMalloc( n * sizeof( *all ) ) ) ) return( 0 );
    for( i = 0, o = _wpQueryContent( bin, NULL, QC_FIRST ); o && i < n; o = _wpQueryContent( bin, o, QC_NEXT ) )
        if( wrp_wps_in_trash( o ) ) all[i++] = o;
    n = i;
    for( i = 0; i < n; i++ ) gone += delete_for_good( all[i] );
    SOMFree( all );
    return( gone );
}

SOM_Scope BOOL SOMLINK wptr_wpMenuItemSelected( WPTrashBin *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    if( ulMenuId != WRP_WPS_MENUID_EMPTYTRASH )
        return( WPTrashBin_parent_WPFolder_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
    wrp_wps_empty_trash( somSelf, hwndFrame, TRUE );
    return( TRUE );
}

SOM_Scope void SOMLINK wptr_wpUnInitData( WPTrashBin *somSelf )
{
    DosEnterCritSec();
    if( the_bin == somSelf ) the_bin = NULL;
    DosExitCritSec();
    WPTrashBin_parent_WPFolder_wpUnInitData( somSelf );
}

/* Full or empty. */
SOM_Scope HPOINTER SOMLINK wptr_wpQueryIcon( WPTrashBin *somSelf )
{
    return( wrp_wps_library_icon( _wpQueryContent( somSelf, NULL, QC_FIRST ) ? "user-trash-full" : "user-trash",
                                  SPTR_FOLDER ) );
}

SOM_Scope HPOINTER SOMLINK wptrM_wpclsQueryIcon( M_WPTrashBin *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "user-trash", SPTR_FOLDER ) );
}

SOM_Scope PSZ SOMLINK wptrM_wpclsQueryTitle( M_WPTrashBin *somSelf )
{
    (void)somSelf;
    return( TRASH_DIR );
}
