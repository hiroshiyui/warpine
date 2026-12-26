/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdisk.c - WPDisk: a file-system device, one per drive, held by the
 * Drives folder (wpdrives.c). DRIVENUM=n names the drive (1 for A:); the
 * title is "Drive X" and the object ID <WRP_DRIVE_X> (Warpine's own), so
 * the Drives folder finds each drive's object again. Opening it opens the
 * drive's root folder in the view asked for (the Settings view stays the
 * disk's own). Its Settings notebook has a Details page (wpsettings.c).
 * Warpine's drives are directories of the host, never removable media, so
 * lock and eject do nothing (the Reference's NO_ERROR for a drive that
 * does not support them) and the pop-up menu has neither; its Check disk
 * item reports the drive's space and contents. The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#include <os2.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "wpdisk.ih"
#include "wpsint.h"

/* The key its drive is saved under (wpSaveLong). */
#define DISK_KEY_DRIVE 1
/* The last drive number (Z:). */
/* How many entries Check disk reads, and how deep, before it stops (a
 * bound, so a huge host directory cannot hold the menu's thread long). */
#define CHECK_MAX_ENTRIES 65536UL
#define CHECK_MAX_DEPTH   32
/* What Check disk reads in a directory: everything, hidden and system too. */
#define CHECK_ATTRIBUTES  ( FILE_DIRECTORY | FILE_HIDDEN | FILE_SYSTEM | FILE_READONLY | FILE_ARCHIVED )

/* The drive's letter, or 0 for none. */
static char letter_of( ULONG drive )
{
    return( drive >= 1 && drive <= LAST_DRIVE ? (char)( 'A' + drive - 1 ) : 0 );
}

static void set_drive( WPDisk *somSelf, ULONG drive )
{
    WPDiskData *somThis = WPDiskGetData( somSelf );
    char        title[16];
    _drive = drive;
    snprintf( title, sizeof( title ), WRP_WPS_DRIVE_TITLE, letter_of( drive ) );
    _wpSetTitle( somSelf, title );
}

SOM_Scope ULONG SOMLINK wpds_wpQueryLogicalDrive( WPDisk *somSelf )
{
    return( WPDiskGetData( somSelf )->drive );
}

SOM_Scope WPRootFolder *SOMLINK wpds_wpQueryRootFolder( WPDisk *somSelf )
{
    char      root[4] = "?:\\";
    WPObject *obj;
    if( !( root[0] = letter_of( WPDiskGetData( somSelf )->drive ) ) ) return( 0 );
    WPRootFolderNewClass( WPRootFolder_MajorVersion, WPRootFolder_MinorVersion );
    if( !( obj = _wpclsQueryObjectFromPath( _WPFileSystem, root ) ) ) return( 0 );
    _wpUnlockObject( obj );
    return( _somIsA( obj, _WPRootFolder ) ? (WPRootFolder *)obj : 0 );
}

SOM_Scope BOOL SOMLINK wpds_wpSetup( WPDisk *somSelf, PSZ pszSetupString )
{
    char  value[8];
    ULONG cb = sizeof( value );
    if( !WPDisk_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( _wpScanSetupString( somSelf, pszSetupString, "DRIVENUM", value, &cb ) ) {
        ULONG drive = strtoul( value, NULL, 10 );
        if( !letter_of( drive ) ) return( FALSE );
        set_drive( somSelf, drive );
    }
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wpds_wpSaveState( WPDisk *somSelf )
{
    return( WPDisk_parent_WPAbstract_wpSaveState( somSelf )
            && _wpSaveLong( somSelf, "WPDisk", DISK_KEY_DRIVE, WPDiskGetData( somSelf )->drive ) );
}

SOM_Scope BOOL SOMLINK wpds_wpRestoreState( WPDisk *somSelf, ULONG ulReserved )
{
    ULONG drive = 0;
    if( !WPDisk_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreLong( somSelf, "WPDisk", DISK_KEY_DRIVE, &drive ) && letter_of( drive ) )
        WPDiskGetData( somSelf )->drive = drive;
    return( TRUE );
}

/* The root folder's view, but for the disk's own Settings. */
SOM_Scope HWND SOMLINK wpds_wpOpen( WPDisk *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    WPRootFolder *root;
    if( ulView == OPEN_SETTINGS || !( root = _wpQueryRootFolder( somSelf ) ) )
        return( WPDisk_parent_WPAbstract_wpOpen( somSelf, hwndCnr, ulView, param ) );
    return( _wpViewObject( root, hwndCnr, ulView == OPEN_DEFAULT ? OPEN_CONTENTS : ulView, param ) );
}

/* The parent's pages, then Details on top. */
SOM_Scope BOOL SOMLINK wpds_wpAddSettingsPages( WPDisk *somSelf, HWND hwndNotebook )
{
    BOOL ok = WPDisk_parent_WPAbstract_wpAddSettingsPages( somSelf, hwndNotebook );
    return( _wpAddDiskDetailsPage( somSelf, hwndNotebook ) != 0 && ok );
}

SOM_Scope ULONG SOMLINK wpds_wpAddDiskDetailsPage( WPDisk *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( (WPObject *)somSelf, hwndNotebook, WRP_PAGE_DISK ) );
}

SOM_Scope ULONG SOMLINK wpds_wpEjectDisk( WPDisk *somSelf )
{
    (void)somSelf;
    return( NO_ERROR );
}

SOM_Scope ULONG SOMLINK wpds_wpLockDrive( WPDisk *somSelf, BOOL fLock )
{
    (void)somSelf;
    (void)fLock;
    return( NO_ERROR );
}

/* Media present, unlocked, no locks (the Reference's status 1). */
#define LOCK_STATUS_MEDIA 1UL

SOM_Scope ULONG SOMLINK wpds_wpQueryDriveLockStatus( WPDisk *somSelf, PULONG pulLockStatus, PULONG pulLockCount )
{
    (void)somSelf;
    if( !pulLockStatus || !pulLockCount ) return( ERROR_INVALID_PARAMETER );
    *pulLockStatus = LOCK_STATUS_MEDIA;
    *pulLockCount = 0;
    return( NO_ERROR );
}

SOM_Scope BOOL SOMLINK wpds_wpSetCorrectDiskIcon( WPDisk *somSelf )
{
    HPOINTER icon = _wpclsQueryIcon( (M_WPObject *)_somGetClass( somSelf ) );
    return( icon != NULLHANDLE && _wpSetIcon( somSelf, icon ) );
}

/* What Check disk found on a drive. */
struct disk_usage {
    ULONG              directories, files, unreadable, entries;
    unsigned long long bytes;
    BOOL               cut;
};

/* The entries under `path` (CCHMAXPATH bytes, a directory's name ending
 * in a backslash, `len` long) counted into `u`, its subdirectories too. */
static void count_directory( char *path, size_t len, int depth, struct disk_usage *u )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        found = 1;
    APIRET       rc;
    if( len + 2 > CCHMAXPATH ) { u->unreadable++; return; }
    strcpy( path + len, "*" );
    if( ( rc = DosFindFirst( path, &dir, CHECK_ATTRIBUTES, &ff, sizeof( ff ), &found, FIL_STANDARD ) ) != NO_ERROR ) {
        /* An empty directory matches nothing; any other failure is one
         * the report counts (code review 2026-12-05). */
        if( rc != ERROR_NO_MORE_FILES ) u->unreadable++;
        path[len] = '\0';
        return;
    }
    do {
        size_t name = strlen( ff.achName );
        if( strcmp( ff.achName, "." ) == 0 || strcmp( ff.achName, ".." ) == 0 ) continue;
        if( ++u->entries > CHECK_MAX_ENTRIES ) { u->cut = TRUE; break; }
        if( !( ff.attrFile & FILE_DIRECTORY ) ) {
            u->files++;
            u->bytes += ff.cbFile;
            continue;
        }
        u->directories++;
        if( depth >= CHECK_MAX_DEPTH || len + name + 2 > CCHMAXPATH ) { u->cut = TRUE; continue; }
        memcpy( path + len, ff.achName, name );
        strcpy( path + len + name, "\\" );
        count_directory( path, len + name + 1, depth + 1, u );
        if( u->cut && u->entries > CHECK_MAX_ENTRIES ) break;
    } while( ( found = 1, DosFindNext( dir, &ff, sizeof( ff ), &found ) ) == NO_ERROR );
    DosFindClose( dir );
    path[len] = '\0';
}

/* Kilobytes of `units` allocation units, in 64 bits (wpsettings.c's). */
static unsigned long long disk_kb( ULONG units, const FSALLOCATE *a )
{
    return( (unsigned long long)units * a->cSectorUnit * a->cbSector / 1024 );
}

/* One line of the report at `at` of `buf` (cb bytes), then `ends` line
 * ends; where the next one goes. */
static ULONG add_line( char *buf, ULONG cb, ULONG at, int ends, const char *format, ... )
{
    va_list args;
    int     n;
    va_start( args, format );
    n = vsnprintf( buf + at, cb - at, format, args );
    va_end( args );
    if( n < 0 ) return( at );
    at = (ULONG)n < cb - at ? at + (ULONG)n : cb - 1;
    while( ends-- > 0 && at + 1 < cb ) buf[at++] = '\n';
    buf[at] = '\0';
    return( at );
}

BOOL wrp_wps_disk_report( ULONG drive, char *buf, ULONG cb )
{
    char              path[CCHMAXPATH] = "?:\\";
    ULONG             at;
    FSALLOCATE        a;
    struct disk_usage u;
    if( !buf || !cb || !( path[0] = letter_of( drive ) ) ) return( FALSE );
    if( DosQueryFSInfo( drive, FSIL_ALLOC, &a, sizeof( a ) ) != NO_ERROR ) return( FALSE );
    memset( &u, 0, sizeof( u ) );
    count_directory( path, 3, 0, &u );
    /* A line each; what does not fit the caller's buffer is cut. */
    at = add_line( buf, cb, 0, 2, TR( "Drive %c:" ), letter_of( drive ) );
    at = add_line( buf, cb, at, 1, TR( "%llu KB total disk space" ), disk_kb( a.cUnit, &a ) );
    at = add_line( buf, cb, at, 1, TR( "%llu KB in %lu files" ), ( u.bytes + 1023 ) / 1024, (unsigned long)u.files );
    at = add_line( buf, cb, at, 1, TR( "%lu directories" ), (unsigned long)u.directories );
    at = add_line( buf, cb, at, 2, TR( "%llu KB available" ), disk_kb( a.cUnitAvail, &a ) );
    if( u.unreadable ) at = add_line( buf, cb, at, 1, TR( "%lu directories could not be read." ), (unsigned long)u.unreadable );
    add_line( buf, cb, at, 0, "%s",
              u.cut ? TR( "The check stopped before the end: the drive has too many entries or levels." )
                    : TR( "The drive is a directory of the host; the host checks its file system." ) );
    return( TRUE );
}

/* Check disk after Open. */
SOM_Scope BOOL SOMLINK wpds_wpModifyPopupMenu( WPDisk *somSelf, HWND hwndMenu, HWND hwndCnr, ULONG iPosition )
{
    MENUITEM mi;
    if( !WPDisk_parent_WPAbstract_wpModifyPopupMenu( somSelf, hwndMenu, hwndCnr, iPosition ) ) return( FALSE );
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = (SHORT)SHORT1FROMMR( WinSendMsg( hwndMenu, MM_ITEMPOSITIONFROMID, MPFROM2SHORT( WPMENUID_OPEN, FALSE ), 0 ) ) + 1;
    mi.afStyle = MIS_TEXT;
    mi.id = WPMENUID_CHKDSK;
    WinSendMsg( hwndMenu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( TR( "~Check disk..." ) ) );
    return( TRUE );
}

/* Check disk: the drive's report in a message box over the frame. */
SOM_Scope BOOL SOMLINK wpds_wpMenuItemSelected( WPDisk *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    char report[1024], title[WP_MAX_TITLE + 32];
    if( ulMenuId != WPMENUID_CHKDSK ) return( WPDisk_parent_WPAbstract_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
    if( !wrp_wps_disk_report( WPDiskGetData( somSelf )->drive, report, sizeof( report ) ) )
        snprintf( report, sizeof( report ), TR( "Drive %c: is not there." ), letter_of( WPDiskGetData( somSelf )->drive ) );
    snprintf( title, sizeof( title ), TR( "Check disk - %s" ), wrp_wps_shown_title( somSelf ) );
    WinMessageBox( HWND_DESKTOP, hwndFrame, report, title, 0, MB_OK | MB_INFORMATION | MB_MOVEABLE );
    return( TRUE );
}

SOM_Scope HPOINTER SOMLINK wpdsM_wpclsQueryIcon( M_WPDisk *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "drive-harddisk", SPTR_FOLDER ) );
}

SOM_Scope PSZ SOMLINK wpdsM_wpclsQueryTitle( M_WPDisk *somSelf )
{
    (void)somSelf;
    return( "Disk" );
}

SOM_Scope ULONG SOMLINK wpdsM_wpclsQueryDefaultView( M_WPDisk *somSelf )
{
    (void)somSelf;
    return( OPEN_CONTENTS );
}

/* The object of drive `drive` (1 for A:), found by its object ID or made
 * in `drives`, locked; NULL for a drive number out of range. */
WPObject *wrp_wps_disk_object( ULONG drive, WPFolder *drives )
{
    char      id[16], setup[48];
    HOBJECT   h;
    WPObject *obj;
    if( !letter_of( drive ) ) return( 0 );
    snprintf( id, sizeof( id ), "<WRP_DRIVE_%c>", letter_of( drive ) );
    if( ( h = WinQueryObject( id ) ) && ( obj = _wpclsQueryObject( _WPObject, h ) ) ) {
        if( _somIsA( obj, _WPDisk ) ) return( obj );
        _wpUnlockObject( obj );
        return( 0 );
    }
    snprintf( setup, sizeof( setup ), "DRIVENUM=%lu;OBJECTID=%s", (unsigned long)drive, id );
    WPDiskNewClass( WPDisk_MajorVersion, WPDisk_MinorVersion );
    return( _wpclsNew( _WPDisk, 0, setup, drives, TRUE ) );
}
