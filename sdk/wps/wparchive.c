/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wparchive.c - the desktop's archives (round eight S7): what the
 * Desktop's Archive page sets (wpAddDesktopArcRest1Page) and what
 * WPSHELL /DESKTOP does with it at each start.
 *
 * OS/2's Archive page has "Create archive at each system restart" and
 * "Display recovery choices at every system restart"; the last three
 * starts are kept, and the recovery choices start the system with one of
 * them (the public tip files and OS2World's pages, doc/sources.md). The
 * rest is Warpine's own (doc/unverified.md): the settings under the user
 * profile's WrpWPS:Archive (Create, Recovery, Timeout in seconds), and
 * each archive a folder C:\OS2\ARCHIVES\<n>, 1 the newest, holding copies
 * of the user and system profiles and CONFIG.SYS with a WHEN file naming
 * the time it was made. A new archive is made in ...\NEW, its WHEN file
 * written last, and takes its place as 1 only once it is whole, so one that
 * fails (a full disk) costs none of the others; one without its WHEN file is
 * not put back (code review 2026-12-17).
 */
#define INCL_DOSFILEMGR
#define INCL_DOSMISC
#define INCL_DOSDATETIME
#define INCL_WINSHELLDATA
#define INCL_WINWINDOWMGR
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <wpobject.h>
#include "wpsint.h"

#define ARCHIVE_APP      "WrpWPS:Archive"
#define ARCHIVE_CREATE   "Create"
#define ARCHIVE_RECOVERY "Recovery"
#define ARCHIVE_TIMEOUT  "Timeout"
#define ARCHIVE_FOLDER   "\\OS2\\ARCHIVES"
#define ARCHIVE_WHEN     "WHEN"
#define NEW_SUFFIX       ".NEW"

/* The files kept: each one's place from the boot drive's root, and its
 * name in an archive. */
static const struct {
    const char *path;
    const char *name;
} kept[] = {
    { "\\OS2\\OS2.INI",    "OS2.INI" },
    { "\\OS2\\OS2SYS.INI", "OS2SYS.INI" },
    { "\\CONFIG.SYS",      "CONFIG.SYS" },
};
#define KEPT ( sizeof( kept ) / sizeof( kept[0] ) )

/* The boot drive's letter (QSV_BOOT_DRIVE, 1 for A:), C when unknown. */
static char boot_drive( void )
{
    ULONG d = 0;
    if( DosQuerySysInfo( QSV_BOOT_DRIVE, QSV_BOOT_DRIVE, &d, sizeof( d ) ) != NO_ERROR || d < 1 || d > 26 ) d = 3;
    return( (char)( 'A' + d - 1 ) );
}

/* The archive being made, in the folder NEW. */
#define ARCHIVE_NEW 0

/* `out` (CCHMAXPATH): archive n's folder, or with `name` a file in it. */
static void archive_path( char *out, ULONG n, const char *name )
{
    char folder[12];
    if( n == ARCHIVE_NEW ) strcpy( folder, "NEW" );
    else snprintf( folder, sizeof( folder ), "%lu", (unsigned long)n );
    snprintf( out, CCHMAXPATH, "%c:" ARCHIVE_FOLDER "\\%s%s%s", boot_drive(), folder, name ? "\\" : "", name ? name : "" );
}

/* Delete `file`, a read-only one too (a copy of a read-only CONFIG.SYS is
 * one, and DosDelete refuses it: code review 2026-12-17). */
static APIRET delete_file( const char *file )
{
    FILESTATUS3 st;
    APIRET      rc = DosDelete( (PSZ)file );
    if( rc != ERROR_ACCESS_DENIED || DosQueryPathInfo( (PSZ)file, FIL_STANDARD, &st, sizeof( st ) ) != NO_ERROR
        || !( st.attrFile & FILE_READONLY ) ) return( rc );
    st.attrFile &= ~FILE_READONLY;
    DosSetPathInfo( (PSZ)file, FIL_STANDARD, &st, sizeof( st ), 0 );
    return( DosDelete( (PSZ)file ) );
}

static BOOL exists( const char *path )
{
    FILESTATUS3 st;
    return( DosQueryPathInfo( (PSZ)path, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
}

void wrp_wps_archive_settings( BOOL *create, BOOL *recovery, ULONG *timeout )
{
    LONG t;
    if( create ) *create = PrfQueryProfileInt( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_CREATE, 0 ) != 0;
    if( recovery ) *recovery = PrfQueryProfileInt( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_RECOVERY, 0 ) != 0;
    t = PrfQueryProfileInt( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_TIMEOUT, WRP_WPS_ARCHIVE_TIMEOUT );
    if( timeout ) *timeout = t < 0 ? 0 : t > WRP_WPS_ARCHIVE_TIMEOUT_MAX ? WRP_WPS_ARCHIVE_TIMEOUT_MAX : (ULONG)t;
}

BOOL wrp_wps_set_archive_settings( BOOL create, BOOL recovery, ULONG timeout )
{
    char t[16];
    if( timeout > WRP_WPS_ARCHIVE_TIMEOUT_MAX ) timeout = WRP_WPS_ARCHIVE_TIMEOUT_MAX;
    snprintf( t, sizeof( t ), "%lu", (unsigned long)timeout );
    return( PrfWriteProfileString( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_CREATE, create ? "1" : "0" )
            && PrfWriteProfileString( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_RECOVERY, recovery ? "1" : "0" )
            && PrfWriteProfileString( HINI_USERPROFILE, ARCHIVE_APP, ARCHIVE_TIMEOUT, t ) );
}

/* Archive n deleted with every file in it: a file someone else put there
 * would otherwise keep its folder, and the next archive could not take
 * its place (code review 2026-12-16). Folders in it are not looked into;
 * one left keeps the archive, and archive_now reports it. */
static void remove_archive( ULONG n )
{
    char         path[CCHMAXPATH], file[CCHMAXPATH];
    HDIR         hdir = HDIR_CREATE;
    FILEFINDBUF3 found;
    ULONG        count = 1;
    archive_path( path, n, "*" );
    if( DosFindFirst( path, &hdir, FILE_NORMAL | FILE_READONLY | FILE_HIDDEN | FILE_SYSTEM | FILE_ARCHIVED, &found,
                      sizeof( found ), &count, FIL_STANDARD ) == NO_ERROR ) {
        do {
            archive_path( file, n, found.achName );
            delete_file( file );
            count = 1;
        } while( DosFindNext( hdir, &found, sizeof( found ), &count ) == NO_ERROR );
        DosFindClose( hdir );
    }
    archive_path( path, n, NULL );
    DosDeleteDir( path );
}

/* file replaced by fresh: deleted, then fresh moved into its place, tried
 * again a few times, as a program saving the profile between the two
 * makes it anew (code review 2026-12-16). fresh goes on a failure. */
static APIRET replace_file( const char *fresh, const char *file )
{
    APIRET rc = NO_ERROR;
    int    tries;
    for( tries = 0; tries < 5; tries++ ) {
        delete_file( file );
        if( ( rc = DosMove( (PSZ)fresh, (PSZ)file ) ) == NO_ERROR ) return( rc );
        DosSleep( 20 );
    }
    delete_file( fresh );
    return( rc );
}

/* The kept files and the time into ARCHIVE_NEW, an empty folder. */
static APIRET fill_new_archive( void )
{
    char     from[CCHMAXPATH], to[CCHMAXPATH], when[32];
    ULONG    i, written = 0, action;
    DATETIME dt;
    HFILE    hf;
    APIRET   rc, closed;
    /* The profiles are saved whole (written to a new file and renamed),
     * so a copy is never half of one. */
    for( i = 0; i < KEPT; i++ ) {
        snprintf( from, sizeof( from ), "%c:%s", boot_drive(), kept[i].path );
        archive_path( to, ARCHIVE_NEW, kept[i].name );
        if( exists( from ) && ( rc = DosCopy( from, to, DCPY_EXISTING ) ) != NO_ERROR ) return( rc );
    }
    DosGetDateTime( &dt );
    snprintf( when, sizeof( when ), "%04u-%02u-%02u %02u:%02u:%02u", dt.year, dt.month, dt.day, dt.hours, dt.minutes,
              dt.seconds );
    archive_path( to, ARCHIVE_NEW, ARCHIVE_WHEN );
    if( ( rc = DosOpen( to, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                        OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL ) ) != NO_ERROR )
        return( rc );
    rc = DosWrite( hf, when, (ULONG)strlen( when ), &written );
    if( rc == NO_ERROR && written != strlen( when ) ) rc = ERROR_DISK_FULL;
    closed = DosClose( hf );
    return( rc != NO_ERROR ? rc : closed );
}

ULONG wrp_wps_archive_now( void )
{
    char   from[CCHMAXPATH], to[CCHMAXPATH];
    ULONG  n;
    APIRET rc;
    snprintf( to, sizeof( to ), "%c:\\OS2", boot_drive() );
    DosCreateDir( to, NULL );
    snprintf( to, sizeof( to ), "%c:" ARCHIVE_FOLDER, boot_drive() );
    DosCreateDir( to, NULL );
    remove_archive( ARCHIVE_NEW );      /* one a start left unfinished */
    archive_path( to, ARCHIVE_NEW, NULL );
    if( ( rc = DosCreateDir( to, NULL ) ) != NO_ERROR ) return( rc );
    rc = fill_new_archive();
    /* Whole: the oldest dropped, the others one older. */
    if( rc == NO_ERROR ) remove_archive( WRP_WPS_ARCHIVES );
    for( n = WRP_WPS_ARCHIVES; rc == NO_ERROR && n >= 1; n-- ) {
        archive_path( from, n - 1, NULL );      /* 1's from ARCHIVE_NEW */
        archive_path( to, n, NULL );
        if( exists( from ) ) rc = DosMove( from, to );
    }
    if( rc != NO_ERROR ) remove_archive( ARCHIVE_NEW );
    return( rc );
}

ULONG wrp_wps_archive_list( char when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN] )
{
    ULONG n, count = 0;
    for( n = 1; n <= WRP_WPS_ARCHIVES; n++ ) {
        char   path[CCHMAXPATH];
        HFILE  hf;
        ULONG  action, got = 0;
        when[n - 1][0] = '\0';
        archive_path( path, n, NULL );
        /* A hole (a folder removed by hand) hides none older. */
        if( !exists( path ) ) { snprintf( when[n - 1], WRP_WPS_ARCHIVE_WHEN, "%s", TR( "(none)" ) ); continue; }
        archive_path( path, n, ARCHIVE_WHEN );
        if( DosOpen( path, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                     OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) {
            if( DosRead( hf, when[n - 1], WRP_WPS_ARCHIVE_WHEN - 1, &got ) != NO_ERROR ) got = 0;
            DosClose( hf );
        }
        when[n - 1][got] = '\0';
        if( !got ) snprintf( when[n - 1], WRP_WPS_ARCHIVE_WHEN, "%s", TR( "(no date)" ) );
        count = n;
    }
    return( count );
}

/* Whether `file` opens as a profile: not a later Warpine's, with which no
 * program would start (ADR-0252), nor a damaged one. */
static BOOL is_profile( const char *file )
{
    HINI hini = PrfOpenProfile( WinQueryAnchorBlock( HWND_DESKTOP ), (PSZ)file );
    return( hini && PrfCloseProfile( hini ) );
}

ULONG wrp_wps_restore_archive( ULONG n )
{
    char   from[CCHMAXPATH], to[CCHMAXPATH], fresh[CCHMAXPATH];
    ULONG  i;
    APIRET rc;
    if( n < 1 || n > WRP_WPS_ARCHIVES ) return( ERROR_INVALID_PARAMETER );
    archive_path( from, n, NULL );
    if( !exists( from ) ) return( ERROR_PATH_NOT_FOUND );
    /* Without its WHEN file it was never finished. */
    archive_path( from, n, ARCHIVE_WHEN );
    if( !exists( from ) ) return( ERROR_FILE_NOT_FOUND );
    for( i = 0; i < KEPT; i++ ) {
        archive_path( from, n, kept[i].name );
        if( strstr( kept[i].name, ".INI" ) && exists( from ) && !is_profile( from ) ) return( ERROR_BAD_FORMAT );
    }
    /* Each kept file the archive holds copied beside its place, every one
     * before any is put there, so a full disk changes nothing and a reader
     * finds each whole or not at all (a file the archive lacks stays as it
     * is). */
    for( i = 0, rc = NO_ERROR; i < KEPT && rc == NO_ERROR; i++ ) {
        archive_path( from, n, kept[i].name );
        snprintf( fresh, sizeof( fresh ), "%c:%s" NEW_SUFFIX, boot_drive(), kept[i].path );
        delete_file( fresh );
        if( exists( from ) ) rc = DosCopy( from, fresh, DCPY_EXISTING );
    }
    for( i = 0; i < KEPT; i++ ) {
        snprintf( to, sizeof( to ), "%c:%s", boot_drive(), kept[i].path );
        snprintf( fresh, sizeof( fresh ), "%s" NEW_SUFFIX, to );
        if( !exists( fresh ) ) continue;
        if( rc == NO_ERROR ) rc = replace_file( fresh, to );
        else delete_file( fresh );
    }
    return( rc );
}
