/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdrives.c - WPDrives: the Drives folder (<WP_DRIVES>). Populating it
 * adds a WPDisk for every drive the process has (DosQueryCurrentDisk's
 * map) to what its directory holds. The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#include <os2.h>
#include "wpdrives.ih"
#include "wpsint.h"

/* The last drive number (Z:). */
#define LAST_DRIVE 26

SOM_Scope BOOL SOMLINK wpdr_wpPopulate( WPDrives *somSelf, ULONG ulReserved, PSZ pszPath, BOOL fFoldersOnly )
{
    ULONG current, map, d;
    if( !WPDrives_parent_WPFolder_wpPopulate( somSelf, ulReserved, pszPath, fFoldersOnly ) ) return( FALSE );
    if( fFoldersOnly || DosQueryCurrentDisk( &current, &map ) != NO_ERROR ) return( TRUE );
    for( d = 1; d <= LAST_DRIVE; d++ ) {
        WPObject *disk;
        if( !( map & ( 1UL << ( d - 1 ) ) ) ) continue;
        if( !( disk = wrp_wps_disk_object( d, (WPFolder *)somSelf ) ) ) continue;
        /* Listed once: a disk added stays locked while it is listed, one
         * already listed gives back the lock just taken. */
        if( !wrp_wps_add_content_locked( (WPFolder *)somSelf, disk ) ) wrp_wps_unlock_if_awake( disk );
    }
    return( TRUE );
}

SOM_Scope HPOINTER SOMLINK wpdrM_wpclsQueryIcon( M_WPDrives *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "computer", SPTR_FOLDER ) );
}

SOM_Scope PSZ SOMLINK wpdrM_wpclsQueryTitle( M_WPDrives *somSelf )
{
    (void)somSelf;
    return( "Drives" );
}
