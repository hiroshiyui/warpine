/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpfind.c - a folder's Find... (round six, ADR-0129 addendum): the folder
 * menu bar's Folder pull-down and the open view's pop-up menu ask for a
 * name pattern and whether to search the sub-folders, search the folder's
 * directory through the drives (DosFindFirst / DosFindNext), and show what
 * they found in the "Find results" folder, as shadows of the objects found
 * (a folder lists only its own objects, ADR-0191 rule 8, so the objects
 * themselves are not listed there; opening a shadow opens its object, as
 * from its own folder). The design is Warpine's own (the Reference names
 * the menu item, not the dialog nor where results go):
 *
 * - the results folder is C:\WARPINE\FIND, made when first needed and
 *   titled "Find results"; each search takes its shadows out first (only
 *   shadows: a file put there stays);
 * - at most FIND_MAX_RESULTS objects, FIND_MAX_DEPTH folders deep,
 *   FIND_MAX_FOLDERS folders listed;
 * - a pattern is a name with the drives' wildcards (* and ?), no path.
 */
#define INCL_DOS
#define INCL_WIN
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include <wpobject.h>
#include <wpfsys.h>
#include <wpfolder.h>
#include <wpshadow.h>
#include "wpsint.h"

#define FIND_DIR          WRP_WPS_FIND_DIR
#define FIND_TITLE        WRP_WPS_FIND_TITLE
#define FIND_MAX_DEPTH    16
/* The most folders one search lists (round six's final review: links
 * inside a drive could make a tree of FIND_MAX_DEPTH levels huge). */
#define FIND_MAX_FOLDERS  4096
/* The most shadows taken out of the results folder before a search. */
#define FIND_MAX_CLEAR    FIND_MAX_RESULTS
#define FIND_CLASS        "WrpFindDialog"
#define FIND_ID_PATTERN   101
#define FIND_ID_SUBFOLDERS 102
#define FIND_CX           260
#define FIND_CY           96
#define FIND_MARGIN       8
#define FIND_BUTTON_CX    72
#define FIND_BUTTON_CY    24
#define FIND_LINE_CY      22
/* The client's window word: the folder's serial. */
#define QW_FIND_SERIAL    0
#define FIND_WORDS        4

/* Whether `p` is a name pattern: not empty, no path, no "..". */
static BOOL pattern_ok( const char *p )
{
    size_t n = p ? strlen( p ) : 0;
    if( n == 0 || n >= CCHMAXPATHCOMP ) return( FALSE );
    if( strpbrk( p, "\\/:" ) || strstr( p, ".." ) ) return( FALSE );
    return( TRUE );
}

/* The results folder, its old shadows taken out. */
static WPFolder *results_folder( void )
{
    WPFolder *f = _wpclsQueryFolder( _WPObject, FIND_DIR, FALSE );
    WPObject *objs[64], *o;
    ULONG     n, i, cleared = 0;
    if( !f ) {
        DosCreateDir( "C:\\WARPINE", NULL );
        DosCreateDir( FIND_DIR, NULL );
        if( !( f = _wpclsQueryFolder( _WPObject, FIND_DIR, FALSE ) ) ) return( 0 );
    }
    if( strcmp( _wpQueryTitle( f ), FIND_TITLE ) ) _wpSetTitle( f, FIND_TITLE );
    _wpPopulate( f, 0, NULL, FALSE );
    /* In batches: each shadow locked as it is collected, deleted after. */
    do {
        n = 0;
        for( o = _wpQueryContent( f, NULL, QC_FIRST ); o && n < 64; o = _wpQueryContent( f, o, QC_NEXT ) ) {
            if( _somIsA( o, _WPShadow ) && wrp_wps_lock_if_awake( o ) ) objs[n++] = o;
        }
        for( i = 0; i < n; i++ ) {
            if( _wpDelete( objs[i], 0 ) != OK_DELETE ) {
                /* This one and the rest of the batch let go (code review
                 * 2026-12-14: the rest stayed locked). */
                for( ; i < n; i++ ) wrp_wps_unlock_if_awake( objs[i] );
                n = 0;
                break;
            }
        }
        cleared += n;
    } while( n == 64 && cleared < FIND_MAX_CLEAR );
    return( f );
}

/* `dir`'s entries matching `pattern` as shadows in `results`, then its
 * sub-folders' with `subfolders`, within `max`, FIND_MAX_DEPTH and
 * `*folders` more folders listed. */
static void search( const char *dir, const char *pattern, BOOL subfolders, ULONG depth,
                    WPFolder *results, ULONG max, ULONG *found, ULONG *folders )
{
    char         spec[CCHMAXPATH], path[CCHMAXPATH];
    FILEFINDBUF3 ff;
    HDIR         h;
    ULONG        cnt;
    size_t       n = strlen( dir );
    if( depth > FIND_MAX_DEPTH || n + 2 >= sizeof( spec ) ) return;
    if( !stricmp( dir, FIND_DIR ) ) return;
    if( *folders == 0 ) return;
    ( *folders )--;
    if( n + 1 + strlen( pattern ) >= sizeof( spec ) ) return;
    strcpy( spec, dir );
    if( spec[n - 1] != '\\' ) strcat( spec, "\\" );
    strcat( spec, pattern );
    h = HDIR_CREATE;
    cnt = 1;
    if( DosFindFirst( spec, &h, FILE_DIRECTORY | FILE_READONLY | FILE_ARCHIVED, &ff, sizeof( ff ), &cnt, FIL_STANDARD ) == NO_ERROR ) {
        do {
            WPObject *obj;
            if( !strcmp( ff.achName, "." ) || !strcmp( ff.achName, ".." ) ) continue;
            if( n + 2 + strlen( ff.achName ) >= sizeof( path ) ) continue;
            strcpy( path, dir );
            if( path[n - 1] != '\\' ) strcat( path, "\\" );
            strcat( path, ff.achName );
            /* Never the results folder itself (code review 2026-12-14). */
            if( !stricmp( path, FIND_DIR ) ) { cnt = 1; continue; }
            if( ( obj = _wpclsQueryObjectFromPath( _WPFileSystem, path ) ) != 0 ) {
                if( wrp_wps_new_shadow( obj, (WPObject *)results, FALSE ) ) ( *found )++;
                _wpUnlockObject( obj );
            }
            cnt = 1;
        } while( *found < max && DosFindNext( h, &ff, sizeof( ff ), &cnt ) == NO_ERROR );
        DosFindClose( h );
    }
    if( !subfolders || *found >= max ) return;
    strcpy( spec, dir );
    if( spec[n - 1] != '\\' ) strcat( spec, "\\" );
    strcat( spec, "*" );
    h = HDIR_CREATE;
    cnt = 1;
    if( DosFindFirst( spec, &h, MUST_HAVE_DIRECTORY | FILE_DIRECTORY | FILE_READONLY | FILE_ARCHIVED,
                      &ff, sizeof( ff ), &cnt, FIL_STANDARD ) != NO_ERROR ) return;
    do {
        if( !strcmp( ff.achName, "." ) || !strcmp( ff.achName, ".." ) ) continue;
        if( n + 2 + strlen( ff.achName ) >= sizeof( path ) ) continue;
        strcpy( path, dir );
        if( path[n - 1] != '\\' ) strcat( path, "\\" );
        strcat( path, ff.achName );
        search( path, pattern, TRUE, depth + 1, results, max, found, folders );
        cnt = 1;
    } while( *found < max && *folders && DosFindNext( h, &ff, sizeof( ff ), &cnt ) == NO_ERROR );
    DosFindClose( h );
}

/* wrp_wps_find listing at most `maxFolders` folders (0: FIND_MAX_FOLDERS). */
WPFolder *wrp_wps_find_within( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG maxFolders,
                               ULONG *found )
{
    char      dir[CCHMAXPATH];
    WPFolder *results;
    ULONG     folders = maxFolders == 0 || maxFolders > FIND_MAX_FOLDERS ? FIND_MAX_FOLDERS : maxFolders;
    if( found ) *found = 0;
    if( !in || !found || !pattern_ok( pattern ) ) return( 0 );
    if( max == 0 || max > FIND_MAX_RESULTS ) max = FIND_MAX_RESULTS;
    if( !_wpQueryFilename( in, dir, TRUE ) ) return( 0 );
    if( !( results = results_folder() ) ) return( 0 );
    search( dir, pattern, subfolders, 0, results, max, found, &folders );
    WRP_WPS_CHECK( "Find" );
    return( results );
}

WPFolder *wrp_wps_find( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG *found )
{
    return( wrp_wps_find_within( in, pattern, subfolders, max, 0, found ) );
}

static MRESULT EXPENTRY find_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == DID_OK ) {
        char      pattern[CCHMAXPATHCOMP];
        ULONG     serial = WinQueryWindowULong( hwnd, QW_FIND_SERIAL ), found = 0;
        /* Not WinQueryButtonCheckstate: its cast of an MRESULT to ULONG
         * is refused at 64 bits. */
        BOOL      sub = SHORT1FROMMR( WinSendDlgItemMsg( hwnd, FIND_ID_SUBFOLDERS, BM_QUERYCHECK, 0, 0 ) ) == 1;
        WPObject *folder;
        WPFolder *results = 0;
        WinQueryDlgItemText( hwnd, FIND_ID_PATTERN, sizeof( pattern ), pattern );
        if( ( folder = wrp_wps_lock_serial( serial ) ) != NULL ) {
            results = wrp_wps_find( (WPFolder *)folder, pattern, sub, FIND_MAX_RESULTS, &found );
            wrp_wps_unlock_serial( serial );
        }
        if( !results ) {
            WinAlarm( HWND_DESKTOP, WA_ERROR );
            return( 0 );
        }
        _wpViewObject( (WPObject *)results, NULLHANDLE, OPEN_CONTENTS, 0 );
        if( !found )
            WinMessageBox( HWND_DESKTOP, HWND_DESKTOP, TR( "No objects were found." ), TR( "Find" ), 0, MB_OK | MB_INFORMATION | MB_MOVEABLE );
        WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        return( 0 );
    }
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == DID_CANCEL ) {
        WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        return( 0 );
    }
    if( msg == WM_PAINT ) {
        RECTL r;
        HPS   ps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( ps, &r, SYSCLR_DIALOGBACKGROUND );
        WinEndPaint( ps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

HWND wrp_wps_find_dialog( WPFolder *folder )
{
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER | FCF_SHELLPOSITION;
    HWND  frame, client, field;
    RECTL r;
    LONG  y;
    if( !folder ) return( NULLHANDLE );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), FIND_CLASS, find_proc, CS_SIZEREDRAW, FIND_WORDS );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, FIND_CLASS, TR( "Find" ), 0, NULLHANDLE, 0, &client );
    if( !frame ) return( NULLHANDLE );
    WinSetWindowULong( client, QW_FIND_SERIAL, wrp_wps_serial( (WPObject *)folder ) );
    r.xLeft = r.yBottom = 0;
    r.xRight = FIND_CX;
    r.yTop = FIND_CY;
    WinCalcFrameRect( frame, &r, FALSE );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE );
    /* From the bottom: the buttons, the check box, the pattern. */
    WinCreateWindow( client, WC_BUTTON, TR( "~Find" ), WS_VISIBLE | BS_PUSHBUTTON | BS_DEFAULT, FIND_MARGIN, FIND_MARGIN,
                     FIND_BUTTON_CX, FIND_BUTTON_CY, client, HWND_TOP, DID_OK, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, TR( "Cancel" ), WS_VISIBLE | BS_PUSHBUTTON, 2 * FIND_MARGIN + FIND_BUTTON_CX,
                     FIND_MARGIN, FIND_BUTTON_CX, FIND_BUTTON_CY, client, HWND_TOP, DID_CANCEL, NULL, NULL );
    y = FIND_MARGIN + FIND_BUTTON_CY + FIND_MARGIN;
    WinCreateWindow( client, WC_BUTTON, TR( "Search ~sub-folders" ), WS_VISIBLE | BS_AUTOCHECKBOX, FIND_MARGIN, y,
                     FIND_CX - 2 * FIND_MARGIN, FIND_LINE_CY, client, HWND_TOP, FIND_ID_SUBFOLDERS, NULL, NULL );
    y += FIND_LINE_CY + 4;
    field = WinCreateWindow( client, WC_ENTRYFIELD, "*", WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL, FIND_MARGIN, y,
                             FIND_CX - 2 * FIND_MARGIN, FIND_LINE_CY - 4, client, HWND_TOP, FIND_ID_PATTERN, NULL, NULL );
    WinSendMsg( field, EM_SETTEXTLIMIT, MPFROMSHORT( CCHMAXPATHCOMP - 1 ), 0 );
    WinShowWindow( frame, TRUE );
    WinSetFocus( HWND_DESKTOP, field );
    return( frame );
}
