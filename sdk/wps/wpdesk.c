/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdesk.c - WPDesktop (ADR-0129 addendum): the desktop folder. The
 * session's desktop is C:\Desktop, which <WP_DESKTOP> names (the host's
 * WinQueryObject maps the ID to its file handle); libwps makes it, a
 * WPDesktop in the root of C:, the first time <WP_DESKTOP> is asked for
 * (wpclsQueryFolder). The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#define INCL_DOSFILEMGR
#include <os2.h>
#include <string.h>
#include "wpdesk.ih"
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

SOM_Scope BOOL SOMLINK wpdk_wpIsCurrentDesktop( WPDesktop *somSelf )
{
    char  path[CCHMAXPATH], want[CCHMAXPATH];
    ULONG cb = sizeof( path );
    if( !_wpQueryRealName( somSelf, path, &cb, TRUE ) ) return( FALSE );
    if( DosQueryPathInfo( WRP_WPS_DESKTOP_PATH, FIL_QUERYFULLNAME, want, sizeof( want ) ) != NO_ERROR ) return( FALSE );
    return( same_name( path, want ) );
}

SOM_Scope PSZ SOMLINK wpdkM_wpclsQueryTitle( M_WPDesktop *somSelf )
{
    (void)somSelf;
    return( "Desktop" );
}

/* The session's desktop, made in the root of C: when it is missing (a
 * directory already there without a desktop's state stays a folder). */
WPObject *wrp_wps_make_desktop( void )
{
    WPObject *root, *desk;
    WPDesktopNewClass( WPDesktop_MajorVersion, WPDesktop_MinorVersion );
    if( ( desk = _wpclsQueryObjectFromPath( _WPFileSystem, WRP_WPS_DESKTOP_PATH ) ) ) {
        _wpUnlockObject( desk );
        return( desk );
    }
    if( !( root = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\" ) ) ) return( 0 );
    desk = _wpclsNew( _WPDesktop, "Desktop", "", (WPFolder *)root, FALSE );
    _wpUnlockObject( root );
    return( desk );
}
