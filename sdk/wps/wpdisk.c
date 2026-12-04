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
 * does not support them). The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include "wpdisk.ih"
#include "wpsint.h"

/* The key its drive is saved under (wpSaveLong). */
#define DISK_KEY_DRIVE 1
/* The last drive number (Z:). */
#define LAST_DRIVE     26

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
    snprintf( title, sizeof( title ), "Drive %c", letter_of( drive ) );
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
