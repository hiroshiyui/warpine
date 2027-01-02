/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdesk.c - WPDesktop (ADR-0129 addendum): the desktop folder. The
 * session's desktop is C:\Desktop, which <WP_DESKTOP> names (the host's
 * WinQueryObject maps the ID to its file handle); libwps makes it, a
 * WPDesktop in the root of C:, the first time <WP_DESKTOP> is asked for
 * (wpclsQueryFolder), and the other system folders the same way. The code
 * is Warpine's own.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#include <os2.h>
#include <string.h>
#include <stdio.h>
#include "wpdesk.ih"
#include <wptrash.h>
#include <wpdrives.h>
#include <wpdisk.h>
#include <wpshadow.h>
#include <wpprint.h>
#include "wpsint.h"

static int same_name( const char *a, const char *b )
{
    for( ; *a && *b; a++, b++ ) {
        char x = *a, y = *b;
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 32 );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 32 );
        if( x != y ) return( 0 );
    }
    return( *a == *b );
}

/* Whether file-system object `obj` is the file or directory `place`. */
static BOOL lies_at( WPObject *obj, const char *place )
{
    char  path[CCHMAXPATH], want[CCHMAXPATH];
    ULONG cb = sizeof( path );
    if( !_wpQueryRealName( (WPFileSystem *)obj, path, &cb, TRUE ) ) return( FALSE );
    if( DosQueryPathInfo( place, FIL_QUERYFULLNAME, want, sizeof( want ) ) != NO_ERROR ) return( FALSE );
    return( same_name( path, want ) );
}

/* Whether file-system object `obj` is the session's desktop folder,
 * C:\Desktop, whatever its class: a directory there before the desktop
 * was first asked for stays the folder it was (wrp_wps_make_system_folder). */
BOOL wrp_wps_is_session_desktop( WPObject *obj )
{
    return( lies_at( obj, WRP_WPS_DESKTOP_PATH ) );
}

SOM_Scope BOOL SOMLINK wpdk_wpIsCurrentDesktop( WPDesktop *somSelf )
{
    return( wrp_wps_is_session_desktop( (WPObject *)somSelf ) );
}

/* The folder's pages, then the Archive page (round eight S7). */
SOM_Scope BOOL SOMLINK wpdk_wpAddSettingsPages( WPDesktop *somSelf, HWND hwndNotebook )
{
    BOOL ok = WPDesktop_parent_WPFolder_wpAddSettingsPages( somSelf, hwndNotebook );
    return( _wpAddDesktopArcRest1Page( somSelf, hwndNotebook ) != 0 && ok );
}

SOM_Scope ULONG SOMLINK wpdk_wpAddDesktopArcRest1Page( WPDesktop *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( (WPObject *)somSelf, hwndNotebook, WRP_PAGE_ARCHIVE ) );
}

SOM_Scope HPOINTER SOMLINK wpdkM_wpclsQueryIcon( M_WPDesktop *somSelf )
{
    (void)somSelf;
    return( wrp_wps_library_icon( "user-desktop", SPTR_FOLDER ) );
}

SOM_Scope PSZ SOMLINK wpdkM_wpclsQueryTitle( M_WPDesktop *somSelf )
{
    (void)somSelf;
    return( "Desktop" );
}

/* The system folders (the PM Reference's predefined object IDs) and their
 * places, the same as the host's table (src/loader/pmwp_objects.rs,
 * SYSTEM_FOLDER_IDS); each is under its parent, named by its title. The
 * places are Warpine's own (unverified). */
static const struct {
    const char *id;
    const char *parent; /* an ID in this table, or a path */
    const char *title;
} system_folders[] = {
    { "<WP_DESKTOP>",       "C:\\",           "Desktop" },
    { "<LOCATION_DESKTOP>", "C:\\",           "Desktop" },
    { "<WP_NOWHERE>",       "C:\\",           "Nowhere" },
    { "<WP_OS2SYS>",        "<WP_DESKTOP>",   "System" },
    { "<WP_CONFIG>",        "<WP_OS2SYS>",    "System Setup" },
    { "<WP_START>",         "<WP_OS2SYS>",    "Startup" },
    { "<WP_DRIVES>",        "<WP_OS2SYS>",    "Drives" },
    { "<WP_TOOLS>",         "<WP_OS2SYS>",    "Productivity" },
    { "<WP_TEMPS>",         "<WP_DESKTOP>",   "Templates" },
    { "<WP_INFO>",          "<WP_DESKTOP>",   "Information" },
    { "<WP_TRASH>",         "C:\\",           "Trash Bin" },
};
#define SYSTEM_FOLDERS ( sizeof( system_folders ) / sizeof( system_folders[0] ) )

/* A system folder, made with its parents when missing (a directory already
 * there stays what it is); NULL for an ID not in the table. Not locked. */
WPObject *wrp_wps_make_system_folder( const char *id )
{
    WPObject *parent, *obj;
    unsigned  i;
    for( i = 0; i < SYSTEM_FOLDERS && strcmp( system_folders[i].id, id ) != 0; i++ ) {}
    if( i == SYSTEM_FOLDERS ) return( 0 );
    parent = system_folders[i].parent[0] == '<' ? wrp_wps_make_system_folder( system_folders[i].parent )
                                                : _wpclsQueryObjectFromPath( _WPFileSystem, (PSZ)system_folders[i].parent );
    if( !parent ) return( 0 );
    if( system_folders[i].parent[0] != '<' ) _wpUnlockObject( parent );
    /* Already there: the parent's directory holds it. */
    {
        char  path[CCHMAXPATH];
        ULONG cb = sizeof( path );
        if( _wpQueryRealName( parent, path, &cb, TRUE ) && strlen( path ) + 1 + strlen( system_folders[i].title ) < sizeof( path ) ) {
            if( path[strlen( path ) - 1] != '\\' ) strcat( path, "\\" );
            strcat( path, system_folders[i].title );
            if( ( obj = _wpclsQueryObjectFromPath( _WPFileSystem, path ) ) ) {
                _wpUnlockObject( obj );
                return( obj );
            }
        }
    }
    if( strcmp( system_folders[i].title, "Desktop" ) == 0 ) {
        WPDesktopNewClass( WPDesktop_MajorVersion, WPDesktop_MinorVersion );
        return( _wpclsNew( _WPDesktop, (PSZ)system_folders[i].title, "", (WPFolder *)parent, FALSE ) );
    }
    if( strcmp( id, "<WP_TRASH>" ) == 0 ) {
        /* Drive C:'s Trash Bin, hidden (ADR-0192). */
        WPObject *bin;
        WPTrashBinNewClass( WPTrashBin_MajorVersion, WPTrashBin_MinorVersion );
        bin = _wpclsNew( _WPTrashBin, (PSZ)system_folders[i].title, "", (WPFolder *)parent, FALSE );
        if( bin ) {
            FILESTATUS3 st;
            if( DosQueryPathInfo( "C:\\Trash Bin", FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR ) {
                st.attrFile |= FILE_HIDDEN;
                DosSetPathInfo( "C:\\Trash Bin", FIL_STANDARD, &st, sizeof( st ), 0 );
            }
        }
        return( bin );
    }
    if( strcmp( id, "<WP_DRIVES>" ) == 0 ) {
        WPDrivesNewClass( WPDrives_MajorVersion, WPDrives_MinorVersion );
        return( _wpclsNew( _WPDrives, (PSZ)system_folders[i].title, "", (WPFolder *)parent, FALSE ) );
    }
    return( _wpclsNew( _WPFolder, (PSZ)system_folders[i].title, "", (WPFolder *)parent, FALSE ) );
}

/* The directory of system folder `i`, into `path` (CCHMAXPATH). */
static void place_of( unsigned i, char *path )
{
    unsigned parent;
    path[0] = '\0';
    for( parent = 0; parent < SYSTEM_FOLDERS && strcmp( system_folders[parent].id, system_folders[i].parent ) != 0; parent++ ) {}
    if( parent < SYSTEM_FOLDERS ) {
        place_of( parent, path );
        strcat( path, "\\" );
    } else {
        strcpy( path, system_folders[i].parent );
    }
    strcat( path, system_folders[i].title );
}

/* The programs' objects the Shell makes for what is installed
 * (apps/wpshell), those of Warpine's own applications. */
#define APP_ID_PREFIX "<WARPINE_APP_"
#define WAP_ID_PREFIX "<WARPINE_WAP_org.warpine."

/* Whether an object ID is one of Warpine's own applications'. */
static BOOL own_application( const char *id )
{
    return( id && ( strncmp( id, APP_ID_PREFIX, sizeof( APP_ID_PREFIX ) - 1 ) == 0
                    || strncmp( id, WAP_ID_PREFIX, sizeof( WAP_ID_PREFIX ) - 1 ) == 0 ) );
}

/* The titles the Shell gives those that are translated. */
static const char *const own_titles[] = { "Text Editor", "System Setup" };

/* A drive's title, "Drive X", in the user's language: one kept for each. */
static PSZ drive_title( WPDisk *disk, PSZ title )
{
    static char shown[LAST_DRIVE][WP_MAX_TITLE];
    char        plain[16];
    ULONG       drive = _wpQueryLogicalDrive( disk );
    if( drive < 1 || drive > LAST_DRIVE ) return( title );
    snprintf( plain, sizeof( plain ), WRP_WPS_DRIVE_TITLE, (int)( 'A' + drive - 1 ) );
    if( strcmp( title, plain ) != 0 ) return( title );
    snprintf( shown[drive - 1], sizeof( shown[0] ), TR( WRP_WPS_DRIVE_TITLE ), (int)( 'A' + drive - 1 ) );
    return( shown[drive - 1] );
}

/* The title of `obj` as the user sees it (ADR-0237): a title Warpine gave
 * an object of its own, while the object keeps it, is shown in the user's
 * language. Which objects those are is told by their place or their
 * object ID, not by the title: a user's folder "Information" stays that.
 * The title itself, a folder's name on the disk, never changes. */
PSZ wrp_wps_shown_title( WPObject *obj )
{
    PSZ      title = _wpQueryTitle( obj );
    unsigned i;
    char     path[CCHMAXPATH];
    if( !title || !*title ) return( title );
    if( _WPShadow && _somIsA( obj, _WPShadow ) ) {
        /* A shadow with its object's title shows it as the object does. */
        WPObject *of = _wpQueryShadowedObject( (WPShadow *)obj, TRUE );
        PSZ       its = of ? _wpQueryTitle( of ) : NULL, shown = its;
        if( its && strcmp( its, title ) == 0 && !_somIsA( of, _WPShadow ) ) shown = wrp_wps_shown_title( of );
        if( of ) _wpUnlockObject( of );
        return( shown == its ? title : shown );
    }
    if( _WPPrinter && _somIsA( obj, _WPPrinter ) ) return( strcmp( title, WRP_WPS_PRINTER_TITLE ) == 0 ? TR( WRP_WPS_PRINTER_TITLE ) : title );
    if( _WPDisk && _somIsA( obj, _WPDisk ) ) return( drive_title( (WPDisk *)obj, title ) );
    if( _WPFileSystem && _somIsA( obj, _WPFileSystem ) ) {
        if( _WPTrashBin && _somIsA( obj, _WPTrashBin ) && strcmp( title, "Trash Bin" ) == 0 ) return( TR( title ) );
        if( strcmp( title, WRP_WPS_FIND_TITLE ) == 0 && lies_at( obj, WRP_WPS_FIND_DIR ) ) return( TR( title ) );
        for( i = 0; i < SYSTEM_FOLDERS; i++ ) {
            if( strcmp( title, system_folders[i].title ) != 0 ) continue;
            place_of( i, path );
            if( lies_at( obj, path ) ) return( TR( title ) );
        }
        return( title );
    }
    for( i = 0; i < sizeof( own_titles ) / sizeof( own_titles[0] ); i++ ) {
        if( strcmp( title, own_titles[i] ) == 0 && own_application( _wpQueryObjectID( obj ) ) ) return( TR( title ) );
    }
    return( title );
}

/* The help panel of the desktop in Warpine's WPHELP.HLP (ADR-0143). */
SOM_Scope ULONG SOMLINK wpdkM_wpclsQueryDefaultHelp( M_WPDesktop *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_DESKTOP, HelpPanelId, HelpLibrary ) );
}
