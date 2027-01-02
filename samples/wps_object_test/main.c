/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * main.c - wps_object_test: WPObject and M_WPObject from the SDK's libwps
 * (ADR-0129), through a class of the program's own (note.idl):
 *   - wpclsNew: no object of WPObject itself; a Note titled by its class,
 *     styled by its class, set up from a setup string (its own TEXT key
 *     beside WPObject's TITLE / OBJECTID / DEFAULTVIEW / style keys, with
 *     "^;" for a semicolon), locked, initialized once (wpInitData) and its
 *     class initialized (wpclsInitData);
 *   - wpScanSetupString's buffer sizes, wpSetTitle's limit, object IDs;
 *   - wpSaveState / wpRestoreState through wpSaveString and the like,
 *     wpRestoreData's size query;
 *   - wpAllocMem / wpFreeMem;
 *   - wpDelete refused for OBJSTYLE_NODELETE, then done (wpUnInitData);
 *   - an object made by somNew: initialized the same way, the class's
 *     default view;
 *   - WPAbstract (Card): stored at once with a handle WinQueryObject finds
 *     by its object ID, which no second object may take; a change saved
 *     by itself; made dormant (somFree) and awakened by wpclsQueryObject
 *     with its title, text and ID; wpFree removes it;
 *   - WinCreateObject (ADR-0130): a Card made when it is first asked for,
 *     its title and setup applied; an ID taken (CO_FAILIFEXISTS,
 *     CO_UPDATEIFEXISTS, CO_REPLACEIFEXISTS); WinSetObjectData, applied
 *     also to an awake object; WinDestroyObject;
 *   - WPFileSystem / WPDataFile: the object of a file the program wrote
 *     (wpclsQueryObjectFromPath), its names, size, dates and types (.TYPE),
 *     its title renaming the file (.LONGNAME for a title no name can be),
 *     kept in its EAs and awakened again after somFree, refused deletion,
 *     then wpFree deleting the file; WPTransient, never stored;
 *   - WPFolder: a directory's object (wpclsQueryFolder too), new folders
 *     and files made in it by wpclsNew, its content (wpPopulate,
 *     wpQueryContent, wpAddToContent / wpDeleteFromContent,
 *     wpContainsFolders), wpQueryFolder, and wpFree deleting a folder with
 *     everything in it; a name the folder has numbered ("Name (2)") for a
 *     new file or a copy;
 *   - a program's own DosMove of a file and of a directory: the file
 *     handles follow (WinQueryObjectPath, WinQueryObject);
 *   - help (ADR-0143): the classes' panels in WPHELP.HLP, an object's own
 *     (wpSetDefaultHelp, HELPPANEL=, HELPLIBRARY=), wpDisplayHelp and the
 *     menu's Help item showing a panel in a help window, HM_DISPLAY_HELP
 *     by number and name, HM_DISMISS_WINDOW, HMERR_* answers;
 *   - Settings notebooks (ADR-0144): the page size, the Settings view and
 *     its pages (Window, General; Program; Sort; Note's own dialog page
 *     and no Window page), inserting first and last, the notebook buttons
 *     (Undo, Default, Help), the Window page's settings (setup keys, the
 *     hide button, a view minimized hiding, kept with the state), titles,
 *     program details and a folder's sort changed through the pages.
 * "save" stores a Card and has another created by WinCreateObject without
 * making it, and ends; a later "load" (another process) finds both by
 * their IDs, makes or awakens them, checks them and frees them.
 * Each check is written as "wps_object_test: <name>: ok" or "... FAIL",
 * then "wps_object_test: done <passed>/<total>".
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <wptrans.h>
#include <wpdataf.h>
#include <wpfolder.h>
#include <wppgm.h>
#include <wpshadow.h>
#include <wpdesk.h>
#include <wplaunch.h>
#include <wpprint.h>
#include <wpdrives.h>
#include "note.h"
#include "note_res.h"

extern int note_inits, note_uninits, note_class_inits;
extern int note_page_inits, note_page_undos;

#define CARD_ID    "<WP_CARD_T>"
#define STORED_ID  "<WP_CARD_P>"
#define CREATED_ID "<WP_CARD_C>"
#define QUEUED_ID  "<WP_CARD_Q>"

static int passed, total;

static void check( const char *name, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "wps_object_test: %s: %s\n", name, ok ? "ok" : "FAIL" );
}

/* WPAbstract within this process. */
static void abstract_checks( void )
{
    Card    *card, *again;
    HOBJECT  h;

    card = (Card *)_wpclsNew( _Card, "Recipe", "OBJECTID=" CARD_ID ";TEXT=flour", NULL, FALSE );
    h = card ? _wpQueryHandle( card ) : NULLHANDLE;
    check( "WPAbstract: stored at once, with a handle", card && h != NULLHANDLE );
    if( !card ) return;
    check( "WinQueryObject: the handle by the object ID", WinQueryObject( CARD_ID ) == h );
    check( "wpQueryHandle: none for an object without storage", _wpQueryHandle( NoteNew() ) == NULLHANDLE );
    check( "WPAbstract: a second object may not take the ID",
           _wpclsNew( _Card, "Copy", "OBJECTID=" CARD_ID, NULL, FALSE ) == NULL );
    check( "wpclsQueryObject: the awake object", _wpclsQueryObject( _WPObject, h ) == card );
    /* A change is saved by itself; a dormant object comes back from the
     * user profile. */
    _wpSetTitle( card, "Pancakes" );
    _wpSetDefaultHelp( card, 7, "MINE.HLP" );
    _wpSetDefaultHelp( card, 130, NULL );
    _somFree( card );
    again = (Card *)_wpclsQueryObject( _WPObject, h );
    check( "wpclsQueryObject: awakened from the user profile",
           again && _somIsA( again, _Card ) && _wpQueryHandle( again ) == h && _wpIsObjectInitialized( again ) );
    if( !again ) return;
    check( "wpRestoreState: the title changed before", strcmp( _wpQueryTitle( again ), "Pancakes" ) == 0 );
    check( "wpRestoreState: the class's own text", strcmp( _cardText( again ), "flour" ) == 0 );
    {
        ULONG panel;
        char  lib[CCHMAXPATH];
        check( "wpRestoreState: the object's help panel, its library the class's again",
               _wpQueryDefaultHelp( again, &panel, lib ) && panel == 130 && strcmp( lib, "WPHELP.HLP" ) == 0 );
    }
    check( "wpRestoreState: the object ID",
           _wpQueryObjectID( again ) && strcmp( _wpQueryObjectID( again ), CARD_ID ) == 0 );
    _wpFree( again );
    check( "wpFree: no longer stored",
           WinQueryObject( CARD_ID ) == NULLHANDLE && _wpclsQueryObject( _WPObject, h ) == NULL );
}

/* Whether WinEnumObjectClasses lists `name` with `module` (NULL: lists
 * it not at all); also checks that the SDK's own come first, as PMWP. */
static BOOL enum_lists( const char *name, const char *module, BOOL *builtin_first )
{
    ULONG     size = 0, small = 4;
    char      buf[16384];
    POBJCLASS c;
    BOOL      found = FALSE, right = TRUE;
    if( !WinEnumObjectClasses( NULL, &size ) || size == 0 || size > sizeof( buf ) ) return( FALSE );
    /* Too small a buffer: FALSE, and the size needed. */
    if( WinEnumObjectClasses( (POBJCLASS)buf, &small ) || small != size ) return( FALSE );
    if( !WinEnumObjectClasses( (POBJCLASS)buf, &size ) ) return( FALSE );
    c = (POBJCLASS)buf;
    *builtin_first = strcmp( c->pszClassName, "WPObject" ) == 0 && strcmp( c->pszModName, "PMWP" ) == 0;
    for( ; c; c = c->pNext ) {
        if( (char *)c < buf || (char *)c >= buf + size ) return( FALSE );
        if( strcmp( c->pszClassName, name ) == 0 ) {
            found = TRUE;
            right = module && strcmp( c->pszModName, module ) == 0;
        }
    }
    return( module ? found && right : !found );
}

static void check_disk_checks( WPObject *disk );
/* libwps's EA reader (wpsint.h): a value, SOMMalloc'd, or NULL. */
unsigned char *wrp_wps_read_ea( PSZ path, const char *name, ULONG *len );
static void icon_setting_checks( void );
static BOOL exists( const char *name );
/* The mark a package's run of this program leaves in its data folder. */
#define OPENED_MARK "C:\\WARPINE\\DATA\\org.warpine.tests.icons\\OPENED.TXT"

static void library_icon_checks( WPObject *drives, WPObject *disk );

/* The Drives folder (<WP_DRIVES>, WPDrives): a WPDisk per drive, each
 * opening its root folder (WPRootFolder). */
static void drives_checks( void )
{
    WPObject     *drives, *o, *disk_c = 0;
    WPRootFolder *root = 0;
    ULONG         current = 0, map = 0, n = 0, disks = 0, d, cb;
    char          path[CCHMAXPATH];
    HWND          view;
    HAB           hab = WinInitialize( 0 );
    HMQ           hmq = WinCreateMsgQueue( hab, 0 );
    WPDrivesNewClass( WPDrives_MajorVersion, WPDrives_MinorVersion );
    drives = _wpclsQueryFolder( _WPObject, "<WP_DRIVES>", FALSE );
    check( "<WP_DRIVES>: the Drives folder, a WPDrives", drives && _somIsA( drives, _WPDrives )
           && strcmp( _wpQueryTitle( drives ), "Drives" ) == 0 );
    if( !drives ) goto done;
    DosQueryCurrentDisk( &current, &map );
    for( d = 0; d < 26; d++ ) if( map & ( 1UL << d ) ) n++;
    _wpPopulate( (WPFolder *)drives, 0, NULL, FALSE );
    for( o = _wpQueryContent( (WPFolder *)drives, 0, QC_FIRST ); o; o = _wpQueryContent( (WPFolder *)drives, o, QC_NEXT ) ) {
        if( !_somIsA( o, _WPDisk ) ) continue;
        disks++;
        if( _wpQueryLogicalDrive( (WPDisk *)o ) == 3 ) disk_c = o;
    }
    check( "wpPopulate: a WPDisk for every drive", n > 0 && disks == n );
    check( "WPDisk: drive C, its title and object ID", disk_c && strcmp( _wpQueryTitle( disk_c ), "Drive C" ) == 0
           && WinQueryObject( "<WRP_DRIVE_C>" ) == _wpQueryHandle( disk_c ) );
    if( !disk_c ) goto done;
    root = _wpQueryRootFolder( (WPDisk *)disk_c );
    cb = sizeof( path );
    check( "wpQueryRootFolder: C:\\, a WPRootFolder", root && _somIsA( root, _WPRootFolder )
           && _wpQueryRealName( root, path, &cb, TRUE ) && strcmp( path, "C:\\" ) == 0 );
    view = _wpOpen( disk_c, NULLHANDLE, OPEN_DEFAULT, 0 );
    check( "WPDisk wpOpen: the root folder's contents view", view != NULLHANDLE );
    check( "... a view of the root folder", root && _wpFindUseItem( (WPObject *)root, USAGE_OPENVIEW, NULL ) != NULL && _wpClose( (WPObject *)root ) );
    o = _wpclsQueryObject( _WPObject, WinQueryObject( "<WRP_DRIVE_C>" ) );
    check( "the disk found again by its object ID", o == disk_c );
    if( o ) _wpUnlockObject( o );
    check( "wpQueryDisk: the root folder's disk, drive C's", root && (WPObject *)_wpQueryDisk( (WPFileSystem *)root ) == disk_c );
    check( "the root folder titled C:\\, not left without a title (2026-12-14), nor saved as a long name",
           root && strcmp( _wpQueryTitle( (WPObject *)root ), "C:\\" ) == 0 && _wpSaveImmediate( (WPObject *)root )
           && !wrp_wps_read_ea( (PSZ)"C:\\", ".LONGNAME", &cb ) );
    {
        ULONG status = 7, count = 7;
        check( "wpQueryDriveLockStatus: media present, unlocked, no locks",
               _wpQueryDriveLockStatus( (WPDisk *)disk_c, &status, &count ) == NO_ERROR && status == 1 && count == 0
               && _wpQueryDriveLockStatus( (WPDisk *)disk_c, NULL, &count ) == ERROR_INVALID_PARAMETER );
    }
    check( "wpLockDrive / wpEjectDisk: NO_ERROR, no lock or eject on a host directory",
           _wpLockDrive( (WPDisk *)disk_c, TRUE ) == NO_ERROR && _wpEjectDisk( (WPDisk *)disk_c ) == NO_ERROR );
    check( "wpSetCorrectDiskIcon", _wpSetCorrectDiskIcon( (WPDisk *)disk_c ) );
    check_disk_checks( disk_c );
    library_icon_checks( drives, disk_c );
done:
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* WinRegisterObjectClass, WinEnumObjectClasses, WinDeregisterObjectClass,
 * and a stored object's class loaded from its registered DLL. */
static void class_registry_checks( void )
{
    HOBJECT h;
    BOOL    first = FALSE;
    somId   plain = somIdFromString( "Plain" );
    WinDeregisterObjectClass( "Plain" );
    check( "WinRegisterObjectClass: not the SDK's own classes, nor an empty name",
           !WinRegisterObjectClass( "WPObject", "MINE" ) && !WinRegisterObjectClass( "", "MINE" )
           && !WinRegisterObjectClass( "Plain", "" ) );
    check( "WinRegisterObjectClass", WinRegisterObjectClass( "Plain", "WPSPLAIN" ) );
    check( "WinEnumObjectClasses: the SDK's classes first, then the registered one with its DLL",
           enum_lists( "Plain", "WPSPLAIN", &first ) && first && enum_lists( "WPFolder", "PMWP", &first ) );
    check( "WinEnumObjectClasses: a NULL size", !WinEnumObjectClasses( NULL, NULL ) );
    check( "the class is not loaded yet", _somClassFromId( SOMClassMgrObject, plain ) == NULL );
    h = WinCreateObject( "Plain", "p", "", "<WP_DESKTOP>", 0 );
    check( "wpclsQueryObject: the class loaded from its registered DLL (not a WPAbstract: no object)",
           h != NULLHANDLE && _wpclsQueryObject( _WPObject, h ) == NULL
           && _somClassFromId( SOMClassMgrObject, plain ) != NULL );
    WinDestroyObject( h );
    check( "WinDeregisterObjectClass", WinDeregisterObjectClass( "Plain" ) && !WinDeregisterObjectClass( "Plain" )
           && !WinDeregisterObjectClass( "WPObject" ) && enum_lists( "Plain", NULL, &first ) );
}

/* WinCreateObject, WinSetObjectData and WinDestroyObject. */
static void create_checks( void )
{
    HOBJECT h, h2;
    Card   *card;

    h = WinCreateObject( "Card", "Lunch", "TEXT=soup;OBJECTID=" CREATED_ID, "<WP_DESKTOP>", CO_FAILIFEXISTS );
    check( "WinCreateObject: a handle, found by the ID", h != NULLHANDLE && WinQueryObject( CREATED_ID ) == h );
    check( "WinCreateObject: refused for a taken ID (fail if exists)",
           WinCreateObject( "Card", "Other", "OBJECTID=" CREATED_ID, "<WP_DESKTOP>", CO_FAILIFEXISTS ) == NULLHANDLE );
    check( "WinCreateObject: CO_UPDATEIFEXISTS gives the object",
           WinCreateObject( "Card", "", "TEXT=bread;OBJECTID=" CREATED_ID, "<WP_DESKTOP>", CO_UPDATEIFEXISTS ) == h );
    check( "WinSetObjectData: before the object is made", WinSetObjectData( h, "TEXT=stew" ) );
    card = (Card *)_wpclsQueryObject( _WPObject, h );
    check( "wpclsQueryObject: made from what was queued, in order",
           card && _somIsA( card, _Card ) && strcmp( _wpQueryTitle( card ), "Lunch" ) == 0
           && strcmp( _cardText( card ), "stew" ) == 0 && _wpQueryHandle( card ) == h );
    if( !card ) return;
    check( "WinSetObjectData: an awake object, applied when asked for again",
           WinSetObjectData( h, "TEXT=pie;TITLE=Dinner" ) && _wpclsQueryObject( _WPObject, h ) == card
           && strcmp( _cardText( card ), "pie" ) == 0 && strcmp( _wpQueryTitle( card ), "Dinner" ) == 0 );
    h2 = WinCreateObject( "Card", "New", "OBJECTID=" CREATED_ID, "<WP_DESKTOP>", CO_REPLACEIFEXISTS );
    check( "WinCreateObject: CO_REPLACEIFEXISTS, a new object for the ID",
           h2 != NULLHANDLE && h2 != h && WinQueryObject( CREATED_ID ) == h2 && !WinSetObjectData( h, "TEXT=x" ) );
    _somFree( card );
    check( "WinDestroyObject", WinDestroyObject( h2 ) && WinQueryObject( CREATED_ID ) == NULLHANDLE
           && !WinDestroyObject( h2 ) && _wpclsQueryObject( _WPObject, h2 ) == NULL );
    check( "WinCreateObject: a class no program has made is created all the same, and not made",
           ( h = WinCreateObject( "NoSuchClass", "x", "", "<WP_DESKTOP>", 0 ) ) != NULLHANDLE
           && _wpclsQueryObject( _WPObject, h ) == NULL && WinDestroyObject( h ) );
}

/* A file of `text`, created. */
static BOOL make_file( const char *name, const char *text )
{
    HFILE  hf;
    ULONG  action, written;
    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR )
        return( FALSE );
    DosWrite( hf, text, strlen( text ), &written );
    DosClose( hf );
    return( TRUE );
}

/* libwps's Check disk report (its wpsint.h). */
BOOL wrp_wps_disk_report( ULONG drive, char *buf, ULONG cb );

/* The counts in a Check disk report: its files and directories. */
static BOOL report_counts( const char *report, unsigned long *files, unsigned long *dirs )
{
    const char *f = strstr( report, "KB in " ), *d = strstr( report, "files\n" );
    if( !f || !d ) return( FALSE );
    return( sscanf( f, "KB in %lu files", files ) == 1 && sscanf( d, "files\n%lu directories", dirs ) == 1 );
}

/* A disk's Check disk: the item after Open on its pop-up menu, and the
 * report counting what is added to the drive. */
static void check_disk_checks( WPObject *disk )
{
    char          before[512], after[512], text[40];
    unsigned long f0 = 0, d0 = 0, f1 = 0, d1 = 0;
    HWND          menu = _wpDisplayMenu( disk, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
    text[0] = '\0';
    if( menu ) WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( WPMENUID_CHKDSK, sizeof( text ) ), MPFROMP( text ) );
    check( "WPDisk wpModifyPopupMenu: Check disk after Open",
           menu && SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION, MPFROMSHORT( 1 ), 0 ) ) == WPMENUID_CHKDSK
           && strcmp( text, "~Check disk..." ) == 0 );
    if( menu ) WinDestroyWindow( menu );
    check( "Check disk: a report of drive C", wrp_wps_disk_report( 3, before, sizeof( before ) )
           && strncmp( before, "Drive C:", 8 ) == 0 && strstr( before, "KB total disk space" ) && strstr( before, "KB available" )
           && report_counts( before, &f0, &d0 ) );
    DosCreateDir( "C:\\CHKDISK", NULL );
    DosCreateDir( "C:\\CHKDISK\\SUB", NULL );
    make_file( "C:\\CHKDISK\\A.TXT", "a" );
    make_file( "C:\\CHKDISK\\SUB\\B.TXT", "b" );
    check( "... which counts two more directories and two more files",
           wrp_wps_disk_report( 3, after, sizeof( after ) ) && report_counts( after, &f1, &d1 ) && f1 == f0 + 2 && d1 == d0 + 2 );
    check( "... none of a drive that is not there", !wrp_wps_disk_report( 27, after, sizeof( after ) )
           && !wrp_wps_disk_report( 0, after, sizeof( after ) ) );
    DosDelete( "C:\\CHKDISK\\SUB\\B.TXT" );
    DosDelete( "C:\\CHKDISK\\A.TXT" );
    DosDeleteDir( "C:\\CHKDISK\\SUB" );
    DosDeleteDir( "C:\\CHKDISK" );
}

/* An icon's size, from its hot spot in the middle (WrpLoadIcon's). */
static LONG icon_side( HPOINTER h )
{
    POINTERINFO pi;
    return( h && WinQueryPointerInfo( h, &pi ) ? pi.xHotspot * 2 : 0 );
}

/* A fingerprint of icon h's picture: drawn over white in a 32 x 32
 * memory presentation space, its pels' colours summed by place. */
static ULONG icon_print( HPOINTER h )
{
    SIZEL             size = { 32, 32 };
    BITMAPINFOHEADER2 bmih;
    HDC               hdc = DevOpenDC( WinQueryAnchorBlock( HWND_DESKTOP ), OD_MEMORY, "*", 0, NULL, NULLHANDLE );
    HPS               hps = hdc ? GpiCreatePS( WinQueryAnchorBlock( HWND_DESKTOP ), hdc, &size, PU_PELS | GPIT_MICRO | GPIA_ASSOC ) : NULLHANDLE;
    HBITMAP           hbm;
    RECTL             all = { 0, 0, 32, 32 };
    ULONG             sum = 0;
    LONG              x, y;
    if( !hps ) { if( hdc ) DevCloseDC( hdc ); return( 0 ); }
    memset( &bmih, 0, sizeof( bmih ) );
    bmih.cbFix = sizeof( bmih ); bmih.cx = 32; bmih.cy = 32; bmih.cPlanes = 1; bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    WinFillRect( hps, &all, 0xFFFFFF );
    WinDrawPointer( hps, 0, 0, h, DP_NORMAL );
    for( y = 0; y < 32; y++ )
        for( x = 0; x < 32; x++ ) {
            POINTL p = { x, y };
            sum = sum * 31 + (ULONG)GpiQueryPel( hps, &p );
        }
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( sum );
}

/* ICONRESOURCE then ICONFILE: the newer one is the icon kept, after the
 * object is awakened again too (code review 2026-12-14: the older
 * ICONRESOURCE came back at the next start). APPICON.EXE's first icon
 * resource is the Text Editor's picture; a .TXT file's is the library's. */
static void icon_setting_checks( void )
{
    WPObject *card = (WPObject *)_wpclsNew( _Card, "Iconed", "ICONRESOURCE=1,C:\\APPICON.EXE", NULL, FALSE );
    HOBJECT   h = card ? _wpQueryHandle( card ) : NULLHANDLE;
    HPOINTER  module = WrpLoadModuleIcon( "C:\\APPICON.EXE", 1 );
    ULONG     from_module = icon_print( module ), from_file;
    WPObject *again;
    make_file( "C:\\ICONPICK.TXT", "x" );
    check( "ICONRESOURCE: the module's icon", card && module && icon_print( _wpQueryIcon( card ) ) == from_module );
    if( !card ) return;
    _wpSetup( card, "ICONFILE=C:\\ICONPICK.TXT" );
    from_file = icon_print( _wpQueryIcon( card ) );
    check( "ICONFILE after it: the file's icon", from_file != from_module );
    _wpSaveImmediate( card );
    _somFree( card );
    again = _wpclsQueryObject( _WPObject, h );
    check( "... kept when the object is awakened again, the resource not restored over it",
           again && icon_print( _wpQueryIcon( again ) ) == from_file );
    if( again ) _wpFree( again );
    WinDestroyPointer( module );
    DosDelete( "C:\\ICONPICK.TXT" );
}

/* Icons from Warpine's icon library (ADR-0164): folders, the desktop, the
 * Drives folder, disks and root folders, and data files by extension. */
static void library_icon_checks( WPObject *drives, WPObject *disk )
{
    WPObject *folder, *desk, *c, *txt, *other, *again;
    HPOINTER  own;
    make_file( "ICONS.C", "x" );
    make_file( "ICONS.TXT", "x" );
    make_file( "ICONS.ZZZ", "x" );
    make_file( "ICONS2.C", "x" );
    DosCreateDir( "ICONDIR", NULL );
    folder = _wpclsQueryObjectFromPath( _WPFileSystem, "ICONDIR" );
    desk = _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
    c = _wpclsQueryObjectFromPath( _WPFileSystem, "ICONS.C" );
    txt = _wpclsQueryObjectFromPath( _WPFileSystem, "ICONS.TXT" );
    other = _wpclsQueryObjectFromPath( _WPFileSystem, "ICONS.ZZZ" );
    again = _wpclsQueryObjectFromPath( _WPFileSystem, "ICONS2.C" );
    if( !folder || !desk || !c || !txt || !other || !again ) {
        check( "library icons: the objects", FALSE );
        return;
    }
    check( "a folder, the desktop, the Drives folder and a disk: library icons of 32 pels, each its own",
           icon_side( _wpQueryIcon( folder ) ) == 32 && icon_side( _wpQueryIcon( desk ) ) == 32
           && icon_side( _wpQueryIcon( drives ) ) == 32 && icon_side( _wpQueryIcon( disk ) ) == 32
           && _wpQueryIcon( folder ) != _wpQueryIcon( desk ) && _wpQueryIcon( folder ) != _wpQueryIcon( drives )
           && _wpQueryIcon( folder ) != _wpQueryIcon( disk ) && _wpQueryIcon( desk ) != _wpQueryIcon( drives )
           && _wpQueryIcon( folder ) != _wpQueryIcon( other ) );
    check( "data files: an icon by extension, the class's for an unknown one",
           _wpQueryIcon( c ) != _wpQueryIcon( txt ) && _wpQueryIcon( c ) != _wpQueryIcon( other )
           && _wpQueryIcon( txt ) != _wpQueryIcon( other )
           && _wpQueryIcon( other ) == _wpclsQueryIcon( (M_WPObject *)_somGetClass( other ) ) );
    check( "... one icon for one type, made once", _wpQueryIcon( c ) == _wpQueryIcon( again ) );
    {
        HPOINTER txt_icon = _wpQueryIcon( txt );
        check( "... by .TYPE first: ICONS.ZZZ typed C Code shows C's icon, a type of no icon leaves the extension's",
               _wpSetType( (WPFileSystem *)other, "Acme Notes\nC Code", NULL ) && _wpQueryIcon( other ) == _wpQueryIcon( c )
               && _wpSetType( (WPFileSystem *)txt, "Acme Notes", NULL ) && _wpQueryIcon( txt ) == txt_icon );
        _wpSetType( (WPFileSystem *)other, "", NULL );
        _wpSetType( (WPFileSystem *)txt, "", NULL );
    }
    /* Packages (ADR-0165, step 5; the test puts PKG.WAP on drive C, its
     * manifest naming utilities-terminal): a data file shows the icon its
     * manifest names, a program object running it too; a file named like
     * a package that is not one shows the extension's icon. */
    make_file( "JUNK.WAP", "not a package" );
    {
        WPObject  *pkg = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\PKG.WAP" );
        WPObject  *junk = _wpclsQueryObjectFromPath( _WPFileSystem, "JUNK.WAP" );
        WPProgram *runs = (WPProgram *)_wpclsNew( _WPProgram, "Package", "EXENAME=C:\\PKG.WAP", NULL, FALSE );
        HPOINTER   icon = pkg ? _wpQueryIcon( pkg ) : NULLHANDLE;
        check( "a package shows its manifest's icon, of 32 pels, not the class's or the extension's",
               pkg && junk && icon_side( icon ) == 32 && icon != _wpclsQueryIcon( (M_WPObject *)_somGetClass( pkg ) )
               && icon != _wpQueryIcon( junk ) && icon_side( _wpQueryIcon( junk ) ) == 32
               && icon != _wpQueryIcon( other ) );
        check( "... and so does a program object running it; another program shows its class's",
               runs && _wpQueryIcon( (WPObject *)runs ) == icon
               && _wpQueryIcon( (WPObject *)runs ) != _wpclsQueryIcon( (M_WPObject *)_WPProgram ) );
        {
            /* OWN.WAP names an icon file of its own (icon-file). */
            WPObject *own = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\OWN.WAP" );
            HPOINTER  mine = own ? _wpQueryIcon( own ) : NULLHANDLE;
            check( "a package with an icon file shows that icon",
                   own && mine && icon_side( mine ) == 32 && mine != icon && mine != _wpQueryIcon( junk ) );
            if( own ) _wpUnlockObject( own );
        }
        if( runs ) _wpFree( (WPObject *)runs );
        if( pkg ) _wpUnlockObject( pkg );
        if( junk ) _wpUnlockObject( junk );
        DosDelete( "JUNK.WAP" );
    }
    /* Opened as from a folder view (ADR-0165): PKG.WAP runs its program,
     * which, started from a package, leaves OPENED.TXT in its data folder;
     * NEWER.WAP (put there by the test) declares a later format, so it
     * is refused and runs nothing, not even its data folder made. */
    {
        WPObject *pkg = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\PKG.WAP" );
        WPObject *newer = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\NEWER.WAP" );
        int       waited;
        if( pkg ) _wpOpen( pkg, NULLHANDLE, OPEN_DEFAULT, 0 );
        if( newer ) _wpOpen( newer, NULLHANDLE, OPEN_DEFAULT, 0 );
        for( waited = 0; waited < 100 && !exists( OPENED_MARK ); waited++ ) DosSleep( 100 );
        check( "a package opened from a folder runs its program, in its data folder", pkg && exists( OPENED_MARK ) );
        DosSleep( 500 );
        check( "... a package of a later format is refused, nothing of it run",
               newer && !exists( "C:\\WARPINE\\DATA\\org.warpine.tests.newer" ) );
        if( newer ) _wpUnlockObject( newer );
        if( pkg ) _wpUnlockObject( pkg );
    }
    own = WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONWARNING, TRUE );
    check( "... an icon set on the object wins", _wpSetIcon( c, own ) && _wpQueryIcon( c ) == own );
    _wpSetIcon( c, NULLHANDLE );
    _wpUnlockObject( folder );
    _wpUnlockObject( c );
    _wpUnlockObject( txt );
    _wpUnlockObject( other );
    _wpUnlockObject( again );
    DosDelete( "ICONS.C" );
    DosDelete( "ICONS.TXT" );
    DosDelete( "ICONS.ZZZ" );
    DosDelete( "ICONS2.C" );
    DosDeleteDir( "ICONDIR" );
}

static void drop_on_program( HAB hab, WPObject *prog, PROGDETAILS *set );
static void launchpad_program_drop( HAB hab, WPObject *prog );
static void wait_for_runs( HAB hab, WPObject *prog );
static LONG file_size( const char *name );
static void open_with_association( HAB hab, WPObject *prog );
static void menu_page_checks( HAB hab, WPObject *prog );

static BOOL exists( const char *name )
{
    FILESTATUS3 st;
    return( DosQueryPathInfo( name, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
}

/* WPFileSystem, WPDataFile and WPTransient. */
static void file_checks( void )
{
    char          full[CCHMAXPATH], buf[CCHMAXPATH];
    ULONG         cb;
    FDATE         date;
    WPFileSystem *file, *again;
    WPObject     *temp;

    if( !make_file( "WPSFILE.TXT", "hello" ) || DosQueryPathInfo( "WPSFILE.TXT", FIL_QUERYFULLNAME, full, sizeof( full ) ) ) {
        check( "files: a file written", FALSE );
        return;
    }
    file = (WPFileSystem *)_wpclsQueryObjectFromPath( _WPFileSystem, full );
    check( "wpclsQueryObjectFromPath: a WPDataFile, locked, titled by its name",
           file && _somIsA( file, _WPDataFile ) && _wpIsLocked( file ) && strcmp( _wpQueryTitle( file ), "WPSFILE.TXT" ) == 0 );
    if( !file ) return;
    check( "wpclsQueryObjectFromPath: one object per file, any case",
           _wpclsQueryObjectFromPath( _WPFileSystem, "wpsfile.txt" ) == file );
    cb = sizeof( buf );
    check( "wpQueryRealName: qualified and not",
           _wpQueryRealName( file, buf, &cb, TRUE ) && strcmp( buf, full ) == 0
           && _wpQueryFilename( file, buf, FALSE ) && strcmp( buf, "WPSFILE.TXT" ) == 0 );
    cb = 2;
    check( "wpQueryRealName: a buffer too small gives the size", !_wpQueryRealName( file, buf, &cb, FALSE ) && cb == 12 );
    check( "wpQueryFileSize / wpQueryLastWrite / wpQueryEASupport",
           _wpQueryFileSize( file ) == 5 && _wpQueryLastWrite( file, &date, NULL ) == NO_ERROR && date.year > 0
           && _wpQueryEASupport( file ) == NO_ERROR );
    check( "wpSetType / wpQueryType: .TYPE, line feeds between types",
           _wpSetType( file, "Plain Text\nC Code", NULL ) && strcmp( _wpQueryType( file ), "Plain Text\nC Code" ) == 0 );
    /* A title is the file's name: setting it renames the file. */
    check( "wpSetTitle: the file renamed", _wpSetTitle( file, "Notes.txt" ) && exists( "Notes.txt" ) && !exists( "WPSFILE.TXT" )
           && _wpQueryFilename( file, buf, FALSE ) && strcmp( buf, "Notes.txt" ) == 0 );
    check( "wpSetTitle: a title no file name can be, in .LONGNAME",
           _wpSetTitle( file, "Plans: 2026/27" ) && exists( "Plans_ 2026_27" ) && strcmp( _wpQueryTitle( file ), "Plans: 2026/27" ) == 0 );
    _wpSetStyle( file, _wpQueryStyle( file ) | OBJSTYLE_NODELETE );
    /* Dormant, then awakened from its EAs. */
    cb = sizeof( full );
    _wpQueryRealName( file, full, &cb, TRUE );
    _somFree( file );
    again = (WPFileSystem *)_wpclsQueryObjectFromPath( _WPFileSystem, full );
    check( "wpclsQueryObjectFromPath: awakened from the file's EAs",
           again && again != NULL && strcmp( _wpQueryTitle( again ), "Plans: 2026/27" ) == 0
           && strcmp( _wpQueryType( again ), "Plain Text\nC Code" ) == 0 && ( _wpQueryStyle( again ) & OBJSTYLE_NODELETE ) );
    if( !again ) return;
    check( "wpDelete: refused for OBJSTYLE_NODELETE, the file stays", _wpDelete( again, 0 ) == NO_DELETE && exists( full ) );
    _wpSetStyle( again, _wpQueryStyle( again ) & ~OBJSTYLE_NODELETE );
    check( "wpDelete: the file deleted", _wpDelete( again, 0 ) == OK_DELETE && !exists( full ) );
    check( "wpclsQueryObjectFromPath: none for a file that is not there",
           _wpclsQueryObjectFromPath( _WPFileSystem, "NOFILE.TXT" ) == NULL );
    DosCreateDir( "WPSDIR", NULL );
    {
        WPObject *dir = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSDIR" );
        check( "wpclsQueryObjectFromPath: a directory's object is a WPFolder", dir && _somIsA( dir, _WPFolder ) );
        if( dir ) _wpFree( dir );
    }
    check( "wpFree: the directory deleted", !exists( "WPSDIR" ) );
    temp = _wpclsNew( _WPTransient, "Temporary", "", NULL, FALSE );
    check( "WPTransient: made, no handle, nothing stored",
           temp && _wpQueryHandle( temp ) == NULLHANDLE && _wpSaveImmediate( temp ) && _wpFree( temp ) );
}

/* WPFolder: content, new objects in a folder, deleting a whole tree. */
static void folder_checks( void )
{
    char      full[CCHMAXPATH];
    WPFolder *root, *sub;
    WPObject *doc, *readme, *item;
    BOOL      has;
    int       n = 0;

    DosCreateDir( "WPSROOT", NULL );
    make_file( "WPSROOT\\readme.txt", "read me" );
    DosQueryPathInfo( "WPSROOT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    root = _wpclsQueryFolder( _WPObject, full, FALSE );
    check( "wpclsQueryFolder: a path's folder", root && _somIsA( root, _WPFolder ) && !_wpIsLocked( root ) );
    if( !root ) return;
    sub = (WPFolder *)_wpclsNew( _WPFolder, "Projects", "", root, FALSE );
    check( "wpclsNew: a new folder makes its directory", sub && exists( "WPSROOT\\Projects" )
           && strcmp( _wpQueryTitle( sub ), "Projects" ) == 0 && _wpQueryFolder( sub ) == root );
    if( !sub ) return;
    doc = _wpclsNew( _WPDataFile, "Plan: draft", "OBJECTID=<WP_PLAN>", sub, FALSE );
    check( "wpclsNew: a new data file in it, named by its title",
           doc && _somIsA( doc, _WPDataFile ) && exists( "WPSROOT\\Projects\\Plan_ draft" )
           && strcmp( _wpQueryTitle( doc ), "Plan: draft" ) == 0 && _wpQueryFolder( doc ) == sub );
    /* A title the folder has a name for is numbered, the title with it. */
    {
        WPObject *dup = _wpclsNew( _WPDataFile, "Plan: draft", "", sub, FALSE );
        WPObject *dupdir = _wpclsNew( _WPFolder, "Projects", "", root, FALSE );
        check( "wpclsNew: a name the folder has, numbered",
               dup && exists( "WPSROOT\\Projects\\Plan_ draft (2)" ) && strcmp( _wpQueryTitle( dup ), "Plan: draft (2)" ) == 0 );
        check( "wpclsNew: a folder's name numbered",
               dupdir && exists( "WPSROOT\\Projects (2)" ) && strcmp( _wpQueryTitle( dupdir ), "Projects (2)" ) == 0 );
        if( dup ) _wpFree( dup );
        if( dupdir ) _wpFree( dupdir );
    }
    check( "wpclsNew: refused without a folder", _wpclsNew( _WPDataFile, "Loose", "", NULL, FALSE ) == NULL );
    check( "wpQueryContent: what wpclsNew added", _wpQueryContent( sub, NULL, QC_FIRST ) == doc
           && _wpQueryContent( sub, doc, QC_NEXT ) == NULL && _wpQueryContent( sub, NULL, QC_LAST ) == doc );
    /* The root: populated, both entries, folders first or not. */
    _wpPopulate( root, 0, NULL, FALSE );
    for( item = _wpQueryContent( root, NULL, QC_FIRST ); item; item = _wpQueryContent( root, item, QC_NEXT ) ) n++;
    readme = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSROOT\\readme.txt" );
    check( "wpPopulate: the directory's two entries, flagged populated",
           n == 2 && ( _wpQueryFldrFlags( root ) & FOI_POPULATEDWITHALL ) && readme );
    if( readme ) _wpUnlockObject( readme );
    check( "wpContainsFolders", _wpContainsFolders( root, &has ) && has && _wpContainsFolders( sub, &has ) && !has );
    check( "wpDeleteFromContent / wpAddToContent",
           _wpDeleteFromContent( root, readme ) && !_wpDeleteFromContent( root, readme ) && _wpAddToContent( root, readme )
           && _wpQueryContent( root, NULL, QC_LAST ) == readme );
    /* Deleting a folder deletes what is in it. */
    check( "wpFree: a folder with its files deleted", _wpFree( sub ) && !exists( "WPSROOT\\Projects" )
           && _wpQueryContent( root, NULL, QC_FIRST ) == readme );
    check( "wpDelete: the whole tree", _wpDelete( root, 0 ) == OK_DELETE && !exists( "WPSROOT" ) );
}

/* wpCopyObject / wpMoveObject: a Note copied with its state, a file
 * copied and moved between folders, the styles that refuse. */
static void copy_move_checks( void )
{
    char      full[CCHMAXPATH];
    WPFolder *root, *a, *b;
    WPObject *note, *copy, *file, *fcopy;
    note = _wpclsNew( _Note, "Original", "TEXT=kept;NODELETE=YES;NOMOVE=YES;OBJECTID=<WP_ORIG>", NULL, FALSE );
    copy = note ? _wpCopyObject( note, NULL, FALSE ) : NULL;
    check( "wpCopyObject: the class's state copied", copy && _somIsA( copy, _Note ) && copy != note
           && strcmp( _queryText( (Note *)copy ), "kept" ) == 0 && strcmp( _wpQueryTitle( copy ), "Original" ) == 0 );
    check( "... deletable and movable, without the object ID", copy
           && !( _wpQueryStyle( copy ) & ( OBJSTYLE_NODELETE | OBJSTYLE_NOMOVE ) ) && _wpQueryObjectID( copy ) == NULL );
    if( copy ) _wpFree( copy );
    _wpSetStyle( note, _wpQueryStyle( note ) | OBJSTYLE_NOCOPY );
    check( "wpCopyObject: NULL for OBJSTYLE_NOCOPY", _wpCopyObject( note, NULL, FALSE ) == NULL );

    DosCreateDir( "WPSCOPY", NULL );
    DosCreateDir( "WPSCOPY\\A", NULL );
    DosCreateDir( "WPSCOPY\\B", NULL );
    make_file( "WPSCOPY\\A\\list.txt", "eggs" );
    DosQueryPathInfo( "WPSCOPY", FIL_QUERYFULLNAME, full, sizeof( full ) );
    root = _wpclsQueryFolder( _WPObject, full, FALSE );
    a = _wpclsQueryFolder( _WPObject, "WPSCOPY\\A", FALSE );
    b = _wpclsQueryFolder( _WPObject, "WPSCOPY\\B", FALSE );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSCOPY\\A\\list.txt" );
    check( "wpMoveObject: refused for OBJSTYLE_NOMOVE", !_wpMoveObject( note, a ) );
    if( !root || !a || !b || !file ) { check( "copy / move folders", FALSE ); return; }
    /* A file object's handle: WinQueryObject of its name, and back. */
    {
        char     fq[CCHMAXPATH], back[CCHMAXPATH];
        HOBJECT  h = _wpQueryHandle( file );
        WPObject *again;
        DosQueryPathInfo( "WPSCOPY\\A\\list.txt", FIL_QUERYFULLNAME, fq, sizeof( fq ) );
        check( "wpQueryHandle: a file's handle, WinQueryObject's for its name",
               h != NULLHANDLE && ( h >> 16 ) == 3 && WinQueryObject( fq ) == h );
        check( "WinQueryObjectPath: the name back", WinQueryObjectPath( h, back, sizeof( back ) ) && strcmp( back, fq ) == 0 );
        again = _wpclsQueryObject( _WPObject, h );
        check( "wpclsQueryObject: a file handle's object", again == file );
        if( again ) _wpUnlockObject( again );
    }
    _wpSetObjectID( file, "<WP_LIST>" );
    fcopy = _wpCopyObject( file, b, FALSE );
    check( "wpCopyObject: a file copied into a folder", fcopy && exists( "WPSCOPY\\B\\list.txt" )
           && exists( "WPSCOPY\\A\\list.txt" ) && _wpQueryFolder( fcopy ) == b && _wpQueryObjectID( fcopy ) == NULL );
    /* Onto a name the folder has: numbered, titled by the new name. */
    {
        WPObject *c2 = _wpCopyObject( file, b, FALSE ), *c3 = _wpCopyObject( file, b, FALSE );
        check( "wpCopyObject: a name the folder has, numbered", c2 && exists( "WPSCOPY\\B\\list (2).txt" )
               && strcmp( _wpQueryTitle( c2 ), "list (2).txt" ) == 0 && _wpQueryFolder( c2 ) == b );
        check( "... the next free number", c3 && exists( "WPSCOPY\\B\\list (3).txt" ) );
        if( c2 ) _wpFree( c2 );
        if( c3 ) _wpFree( c3 );
    }
    if( fcopy ) _wpFree( fcopy );
    check( "wpMoveObject: a file moved", _wpMoveObject( file, b ) && exists( "WPSCOPY\\B\\list.txt" )
           && !exists( "WPSCOPY\\A\\list.txt" ) && _wpQueryFolder( file ) == b
           && _wpQueryContent( b, NULL, QC_FIRST ) == file );
    check( "wpMoveObject: a folder moved, its objects with it", _wpMoveObject( b, a )
           && exists( "WPSCOPY\\A\\B\\list.txt" ) && _wpQueryFolder( file ) == b && _wpQueryFolder( b ) == a );
    /* The file's handle follows it through the moves and a rename. */
    {
        char     back[CCHMAXPATH], want[CCHMAXPATH];
        HOBJECT  hf = _wpQueryHandle( file );
        WPFolder *c;
        WPObject *ac;
        DosQueryPathInfo( "WPSCOPY\\A\\B\\list.txt", FIL_QUERYFULLNAME, want, sizeof( want ) );
        check( "a file handle follows the file and its directory's move",
               WinQueryObjectPath( hf, back, sizeof( back ) ) && strcmp( back, want ) == 0 );
        check( "wpSetRealName: a directory renamed", _wpSetRealName( b, "Bee" ) && exists( "WPSCOPY\\A\\Bee\\list.txt" ) );
        check( "... the objects inside following", _wpQueryFolder( file ) == b );
        back[0] = '\0';
        WinQueryObjectPath( hf, back, sizeof( back ) );
        check( "... and their handles", strstr( back, "\\A\\Bee\\list.txt" ) != NULL );
        /* A folder copied with everything in it; not into itself. */
        DosCreateDir( "WPSCOPY\\C", NULL );
        c = _wpclsQueryFolder( _WPObject, "WPSCOPY\\C", FALSE );
        ac = c ? _wpCopyObject( (WPObject *)a, c, FALSE ) : NULL;
        check( "wpCopyObject: a folder with its tree", ac && _somIsA( ac, _WPFolder )
               && exists( "WPSCOPY\\C\\A\\Bee\\list.txt" ) && exists( "WPSCOPY\\A\\Bee\\list.txt" ) );
        check( "wpCopyObject: not a folder into itself", _wpCopyObject( (WPObject *)a, a, FALSE ) == NULL );
        check( "wpCopyObject: a folder beside its copy, numbered", c && _wpCopyObject( (WPObject *)a, c, FALSE )
               && exists( "WPSCOPY\\C\\A (2)\\Bee\\list.txt" ) );
    }
    _wpUnlockObject( file );
    _wpSetStyle( note, _wpQueryStyle( note ) & ~OBJSTYLE_NODELETE );
    _wpFree( note );
    check( "wpDelete: the copies' tree", _wpDelete( root, 0 ) == OK_DELETE && !exists( "WPSCOPY" ) );
}

/* The folder an abstract object is in (ADR-0130 addendum 2026-12-05),
 * as WrpWPS:Locations records it. */
static HOBJECT recorded_folder( HOBJECT h )
{
    char    key[9];
    HOBJECT f = NULLHANDLE;
    ULONG   cb = sizeof( f );
    sprintf( key, "%08lX", (unsigned long)h );
    if( !PrfQueryProfileData( HINI_USERPROFILE, "WrpWPS:Locations", key, &f, &cb ) || cb != sizeof( f ) ) return( NULLHANDLE );
    return( f );
}

/* The object of handle `h` among `folder`'s contents. */
static BOOL lists( WPFolder *folder, HOBJECT h )
{
    WPObject *o;
    for( o = _wpQueryContent( folder, NULL, QC_FIRST ); o; o = _wpQueryContent( folder, o, QC_NEXT ) )
        if( _wpQueryHandle( o ) == h ) return( TRUE );
    return( FALSE );
}

/* Whether folder lists the object itself (by pointer: a freed object is
 * never asked anything). */
static BOOL holds( WPFolder *folder, WPObject *obj )
{
    WPObject *o;
    for( o = _wpQueryContent( folder, NULL, QC_FIRST ); o; o = _wpQueryContent( folder, o, QC_NEXT ) )
        if( o == obj ) return( TRUE );
    return( FALSE );
}

/* A folder's listing holds one lock on each object it lists, given back
 * when the object leaves the list (ADR-0191 rule 8; code review
 * 2026-12-12: the Drives folder's, the Trash Bin's and the located
 * abstract objects' locks leaked). */
static void listing_lock_checks( void )
{
    WPFolder *drives = _wpclsQueryFolder( _WPObject, "<WP_DRIVES>", FALSE );
    WPObject *disk;
    if( !drives ) { check( "listing locks: the Drives folder", FALSE ); return; }
    _wpPopulate( drives, 0, NULL, FALSE );
    disk = _wpQueryContent( drives, NULL, QC_FIRST );
    check( "listing locks: a listed disk is locked", disk && _wpIsLocked( disk ) );
    check( "listing locks: taken out of the list, its lock goes back",
           disk && _wpDeleteFromContent( drives, disk ) && !_wpIsLocked( disk ) );
    _wpUnlockObject( (WPObject *)drives );
}

/* A view on another thread (ADR-0191 rule 8, round three): an object's
 * teardown cannot destroy another thread's window, so the view forgets
 * its object and its own thread destroys it (wrp_wps_close_view_later). */
BOOL wrp_wps_close_view_later( HWND frame );
BOOL wrp_wps_view_orphaned( HWND hwnd );
static volatile HWND other_view;
static volatile int  other_done;
static HEV           other_go;

static void APIENTRY view_on_a_thread( ULONG_PTR unused )
{
    HAB      hab = WinInitialize( 0 );
    HMQ      hmq = WinCreateMsgQueue( hab, 0 );
    QMSG     qmsg;
    WPFolder *f;
    (void)unused;
    DosCreateDir( "WPSTHRV", NULL );
    f = (WPFolder *)_wpclsQueryObjectFromPath( _WPFileSystem, "WPSTHRV" );
    other_view = f ? _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    /* Off its message loop until told, so the view is seen orphaned. */
    DosWaitEventSem( other_go, 10000 );
    /* Its loop ends when its view has gone. */
    while( other_view && WinIsWindow( hab, other_view ) && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );
    if( f ) _wpUnlockObject( (WPObject *)f );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    other_done = 1;
}

static void view_thread_checks( void )
{
    HAB   hab = WinQueryAnchorBlock( HWND_DESKTOP );
    TID   tid;
    HWND  frame;
    int   i;
    ULONG posts;
    other_view = NULLHANDLE;
    other_done = 0;
    if( DosCreateEventSem( NULL, &other_go, 0, FALSE ) != NO_ERROR
        || DosCreateThread( &tid, view_on_a_thread, 0, 0, 65536 ) != NO_ERROR ) { check( "view thread: started", FALSE ); return; }
    for( i = 0; i < 100 && !other_view; i++ ) DosSleep( 20 );
    frame = other_view;
    check( "view thread: a folder view open on another thread", frame && WinIsWindow( hab, frame ) );
    check( "view thread: this thread cannot destroy it", frame && !WinDestroyWindow( frame ) );
    check( "view thread: not orphaned while its object lives", frame && !wrp_wps_view_orphaned( frame ) );
    check( "view thread: it is told to go", frame && wrp_wps_close_view_later( frame ) );
    /* Until its thread destroys it, the view asks nothing of its object:
     * the frame, its client and a window in the client say so. */
    check( "view thread: the frame and its client are orphaned",
           frame && wrp_wps_view_orphaned( frame ) && wrp_wps_view_orphaned( WinWindowFromID( frame, FID_CLIENT ) )
           && wrp_wps_view_orphaned( WinQueryWindow( WinWindowFromID( frame, FID_CLIENT ), QW_TOP ) ) );
    DosPostEventSem( other_go );
    for( i = 0; i < 100 && frame && WinIsWindow( hab, frame ); i++ ) DosSleep( 20 );
    check( "view thread: its own thread destroyed it", frame && !WinIsWindow( hab, frame ) );
    for( i = 0; i < 100 && !other_done; i++ ) DosSleep( 20 );
    DosResetEventSem( other_go, &posts );
    DosCloseEventSem( other_go );
}

/* An object made dormant (freed without wpFree, as the class library does
 * with an object no one holds) closes its views as wpFree would: they kept
 * it in their window words after it was freed (ADR-0191 rule 8). */
static void dormant_checks( void )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    WPFolder *f;
    HWND      view;
    DosCreateDir( "WPSDORM", NULL );
    f = _wpclsQueryFolder( _WPObject, "WPSDORM", FALSE );
    view = f ? _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    check( "dormant: a folder view open", view && WinIsWindow( hab, view ) );
    if( f ) {
        _wpUnlockObject( (WPObject *)f );
        _somFree( f );
    }
    check( "dormant: its view closed with it", view && !WinIsWindow( hab, view ) );
    DosDeleteDir( "WPSDORM" );
    WinDestroyMsgQueue( hmq );
}

/* Whether obj has a record in the container of folder view `view`. */
static BOOL in_view( WPObject *obj, HWND view, PMINIRECORDCORE *found )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( obj, USAGE_RECORD, u ) ) != NULL ) {
        PRECORDITEM r = (PRECORDITEM)( u + 1 );
        if( WinQueryWindow( WinQueryWindow( r->hwndCnr, QW_PARENT ), QW_PARENT ) == view ) {
            if( found ) *found = r->pRecord;
            return( TRUE );
        }
    }
    return( FALSE );
}

/* Objects a program adds to a folder's content show in its open views
 * (round eight S1): an object listed with wpAddToContent, at a place of
 * its own in the icon view, and a data file made in the folder; a folder
 * made there shows in its tree view too. */
static void added_content_checks( void )
{
    HAB             hab = WinInitialize( 0 );
    HMQ             hmq = WinCreateMsgQueue( hab, 0 );
    WPFolder       *f;
    HWND            icons, tree;
    WPObject       *first, *added, *made, *sub;
    PMINIRECORDCORE r1 = NULL, r2 = NULL;
    DosCreateDir( "WPSADD", NULL );
    make_file( "WPSADD\\first.txt", "first" );
    f = _wpclsQueryFolder( _WPObject, "WPSADD", FALSE );
    icons = f ? _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    tree = f ? _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_TREE, 0 ) : NULLHANDLE;
    first = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSADD\\first.txt" );
    check( "added content: the icon and tree views open", icons && tree && first && in_view( first, icons, &r1 ) );
    added = _wpclsNew( _WPTransient, "Added", "", NULL, FALSE );
    check( "added content: wpAddToContent lists it", f && added && _wpAddToContent( f, added ) );
    check( "added content: it shows in the open icon view", added && in_view( added, icons, &r2 ) );
    check( "added content: not over the icon there", r1 && r2 && ( r1->ptlIcon.x != r2->ptlIcon.x || r1->ptlIcon.y != r2->ptlIcon.y ) );
    check( "added content: not in the tree view (no folder)", added && !in_view( added, tree, NULL ) );
    check( "added content: listed again, it is refused", f && added && !_wpAddToContent( f, added ) );
    made = f ? _wpclsNew( _WPDataFile, "made.txt", "", f, FALSE ) : NULL;
    check( "added content: a data file made in it shows too", made && in_view( made, icons, NULL ) );
    sub = f ? _wpclsNew( _WPFolder, "Inner", "", f, FALSE ) : NULL;
    check( "added content: a folder made in it shows in both views", sub && in_view( sub, icons, NULL ) && in_view( sub, tree, NULL ) );
    if( icons ) WinSendMsg( WinWindowFromID( icons, FID_CLIENT ), WM_CLOSE, 0, 0 );
    if( tree ) WinSendMsg( WinWindowFromID( tree, FID_CLIENT ), WM_CLOSE, 0, 0 );
    if( added ) {
        _wpDeleteFromContent( f, added );
        _wpFree( added );
    }
    if( made ) _wpDelete( made, 0 );
    if( sub ) _wpDelete( sub, 0 );
    if( first ) _wpDelete( first, 0 );
    if( f ) _wpUnlockObject( (WPObject *)f );
    DosDeleteDir( "WPSADD" );
    WinDestroyMsgQueue( hmq );
}

/* A pointer kept across a call (a pop-up menu's object, a drag item) is
 * used only while it is still an awake object, and locked meanwhile
 * (ADR-0191 rule 8; code review 2026-12-12). */
BOOL wrp_wps_lock_if_awake( WPObject *obj );
ULONG     wrp_wps_serial( WPObject *obj );
WPObject *wrp_wps_lock_serial( ULONG serial );
BOOL      wrp_wps_unlock_serial( ULONG serial );

static void kept_pointer_checks( void )
{
    WPObject *card = _wpclsNew( _Card, "Kept", "TEXT=x", NULL, FALSE );
    WPObject *gone;
    make_file( "WPSKEPT.TXT", "kept" );
    gone = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSKEPT.TXT" );
    check( "kept pointers: an awake object is locked", card && wrp_wps_lock_if_awake( card ) && _wpUnlockObject( card ) );
    check( "kept pointers: an awake file object too", gone && wrp_wps_lock_if_awake( gone ) && _wpUnlockObject( gone ) );
    if( gone ) {
        _wpUnlockObject( gone );
        _wpDelete( gone, 0 );
    }
    /* Compared by address only: the freed object is never read. */
    check( "kept pointers: a freed object's pointer is refused", gone && !wrp_wps_lock_if_awake( gone ) );
    if( card ) _wpFree( card );
    /* Code review 2026-12-12: an object with no handle and no file (a
     * WPTransient) was refused as if freed, so its menu's commands and
     * its drags were dropped. */
    {
        WPObject *t = _wpclsNew( _WPTransient, "Passing", "", NULL, FALSE );
        check( "kept pointers: a transient object is live", t && wrp_wps_lock_if_awake( t ) && _wpUnlockObject( t ) );
        if( t ) _wpFree( t );
        check( "kept pointers: and refused once freed", t && !wrp_wps_lock_if_awake( t ) );
    }
    /* Code review 2026-12-12: a pointer compared by address passed for an
     * object made later at the freed one's address; a serial does not. */
    {
        WPObject *a = _wpclsNew( _WPTransient, "First", "", NULL, FALSE ), *b, *again;
        ULONG     sa = a ? wrp_wps_serial( a ) : 0, sb;
        check( "serials: a live object's finds it, locked",
               sa && ( again = wrp_wps_lock_serial( sa ) ) == a && wrp_wps_unlock_serial( sa ) );
        if( a ) _wpFree( a );
        b = _wpclsNew( _WPTransient, "Second", "", NULL, FALSE );
        sb = b ? wrp_wps_serial( b ) : 0;
        check( "serials: a freed object's finds nothing, the next object has its own",
               !wrp_wps_lock_serial( sa ) && !wrp_wps_unlock_serial( sa ) && sb && sb != sa );
        if( b ) _wpFree( b );
    }
    /* Round three's review: an object listed by the public wpAddToContent
     * (which names it no folder) left in the list when freed. */
    {
        WPFolder *desk = _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
        WPObject *t = _wpclsNew( _WPTransient, "Listed", "", NULL, FALSE );
        check( "kept pointers: a freed object leaves every list it was in",
               desk && t && _wpAddToContent( desk, t ) && holds( desk, t ) && _wpFree( t ) && !holds( desk, t ) );
    }
}

/* Abstract objects in folders (ADR-0130 addendum 2026-12-05): the folder
 * recorded in the user profile, the object listed when its folder is
 * populated (awakened if dormant), the record following a move and gone
 * with the object. */
static void location_checks( void )
{
    WPFolder *a, *b;
    WPObject *card, *again;
    HOBJECT   h;
    DosCreateDir( "WPSLOC", NULL );
    DosCreateDir( "WPSLOC\\A", NULL );
    DosCreateDir( "WPSLOC\\B", NULL );
    a = _wpclsQueryFolder( _WPObject, "WPSLOC\\A", FALSE );
    b = _wpclsQueryFolder( _WPObject, "WPSLOC\\B", FALSE );
    if( !a || !b ) { check( "location folders", FALSE ); return; }
    card = _wpclsNew( _Card, "Shopping", "TEXT=milk", a, FALSE );
    h = card ? _wpQueryHandle( card ) : NULLHANDLE;
    check( "wpclsNew: an abstract object's folder recorded", card && _wpQueryFolder( card ) == a
           && recorded_folder( h ) == _wpQueryHandle( a ) );
    if( !card ) return;
    _somFree( card );
    _wpPopulate( a, 0, NULL, FALSE );
    check( "wpPopulate: the dormant object recorded in the folder, awakened and listed", lists( a, h ) );
    again = _wpclsQueryObject( _WPObject, h );
    check( "... its folder the one that listed it", again && _wpQueryFolder( again ) == a );
    if( !again ) return;
    check( "wpMoveObject: an abstract object's new folder recorded", _wpMoveObject( again, b )
           && recorded_folder( h ) == _wpQueryHandle( b ) && lists( b, h ) && !lists( a, h ) );
    _wpPopulate( b, 0, NULL, FALSE );
    check( "... listed once", lists( b, h ) );
    /* Its stored location changed to A (as another process's move would),
     * then A populated: the object leaves B's list and names A, in one
     * critical section, nothing asked of it (libwps lifetime addendum). */
    {
        HOBJECT ha = _wpQueryHandle( a );
        char    key[9];
        sprintf( key, "%08lX", (unsigned long)h );
        /* A populated once: made dormant and awakened, it populates again. */
        _wpUnlockObject( (WPObject *)a );
        _somFree( a );
        a = _wpclsQueryFolder( _WPObject, "WPSLOC\\A", FALSE );
        check( "wpPopulate: an object located elsewhere moves out of its old list",
               a && PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Locations", key, &ha, sizeof( ha ) )
               && _wpPopulate( a, 0, NULL, FALSE ) && holds( a, again ) && !holds( b, again )
               && _wpQueryFolder( again ) == a );
        check( "... and moved back, listed in B only", _wpMoveObject( again, b ) && holds( b, again ) && !holds( a, again ) );
    }
    _wpUnlockObject( again );
    _wpFree( again );
    check( "wpFree: the record of its folder gone", recorded_folder( h ) == NULLHANDLE );
    check( "wpFree: the object left its folder's content (ADR-0191)", !holds( b, again ) );
    _wpDelete( (WPObject *)_wpclsQueryFolder( _WPObject, "WPSLOC", FALSE ), 0 );
}

/* Two threads asking for one file's object at the same time get the same
 * object (ADR-0191 rule 8): the second to list one takes the first's. */
static WPObject *raced[2];
static char      race_path[CCHMAXPATH];

static void APIENTRY ask_for_file( ULONG_PTR i )
{
    raced[i] = _wpclsQueryObjectFromPath( _WPFileSystem, race_path );
}

static void same_file_checks( void )
{
    int i, same = 0;
    for( i = 0; i < 20; i++ ) {
        TID   t[2];
        ULONG k;
        sprintf( race_path, "WPSRACE%d.TXT", i );
        make_file( race_path, "race" );
        raced[0] = raced[1] = NULL;
        for( k = 0; k < 2; k++ ) DosCreateThread( &t[k], ask_for_file, k, 0, 65536 );
        for( k = 0; k < 2; k++ ) DosWaitThread( &t[k], DCWW_WAIT );
        if( raced[0] && raced[0] == raced[1] ) same++;
        for( k = 0; k < 2; k++ ) if( raced[k] ) _wpUnlockObject( raced[k] );
        if( raced[0] ) _wpDelete( raced[0], 0 );
        if( raced[1] && raced[1] != raced[0] ) _wpDelete( raced[1], 0 );
    }
    check( "wpclsQueryObjectFromPath: one file, one object, asked by two threads at once", same == 20 );
}

/* Two threads awakening one dormant abstract object at once get the same
 * object, the second waiting until the first's is restored (round four:
 * the second's wpclsQueryObject returned NULL). */
static HOBJECT race_handle;

static void APIENTRY ask_for_handle( ULONG_PTR i )
{
    raced[i] = _wpclsQueryObject( _WPObject, race_handle );
}

static void same_handle_checks( void )
{
    int i, same = 0;
    for( i = 0; i < 20; i++ ) {
        TID   t[2];
        ULONG k;
        Card *card = (Card *)_wpclsNew( _Card, "Raced", "TEXT=race", NULL, FALSE );
        if( !card ) break;
        race_handle = _wpQueryHandle( card );
        _somFree( card );
        raced[0] = raced[1] = NULL;
        for( k = 0; k < 2; k++ ) DosCreateThread( &t[k], ask_for_handle, k, 0, 65536 );
        for( k = 0; k < 2; k++ ) DosWaitThread( &t[k], DCWW_WAIT );
        if( raced[0] && raced[0] == raced[1] && _wpIsObjectInitialized( raced[0] ) ) same++;
        for( k = 0; k < 2; k++ ) if( raced[k] ) _wpUnlockObject( raced[k] );
        if( raced[0] ) _wpFree( raced[0] );
        if( raced[1] && raced[1] != raced[0] ) _wpFree( raced[1] );
    }
    check( "wpclsQueryObject: one handle, one object, awakened by two threads at once", same == 20 );
}

/* Stored data is untrusted input (ADR-0191 rule 9): broken object
 * records in the user profile and broken state and type EAs on a file are
 * refused or ignored, never followed. The record's head as libwps writes
 * it (wpsint.h, Warpine's own format), and its EA writer. */
#define RECORD_MAGIC   0x4F505757UL
#define RECORD_VERSION 1UL
BOOL wrp_wps_write_ea( PSZ path, const char *name, const void *value, ULONG len );

static BOOL stored_record( HOBJECT h, const void *rec, ULONG len )
{
    char key[9];
    sprintf( key, "%08lX", (unsigned long)h );
    return( PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Objects", key, (PVOID)rec, len ) );
}

static void corrupt_checks( void )
{
    unsigned char *ea;
    ULONG          cb = 0;
    BOOL           saved;
    static const HOBJECT base = 0x0002FF00UL;
    unsigned char rec[64];
    ULONG         head[3], words[2];
    int           refused = 0, i;
    WPObject     *obj;
    char          key[9];
    /* 1: too short; 2: a name longer than the record; 3: a class that is
     * none; 4: a known class whose saved part claims three entries and has
     * none; 5: a wrong version. */
    stored_record( base + 1, "\1\2\3\4\5", 5 );
    head[0] = RECORD_MAGIC; head[1] = RECORD_VERSION; head[2] = 200;
    memcpy( rec, head, 12 ); memcpy( rec + 12, "Card", 4 );
    stored_record( base + 2, rec, 16 );
    head[2] = 11;
    memcpy( rec, head, 12 ); memcpy( rec + 12, "NoSuchClass", 11 ); memset( rec + 23, 0, 4 );
    stored_record( base + 3, rec, 27 );
    head[2] = 4;
    words[0] = 3; words[1] = 0x7FFFFFFF;
    memcpy( rec, head, 12 ); memcpy( rec + 12, "Card", 4 ); memcpy( rec + 16, words, 8 );
    stored_record( base + 4, rec, 24 );
    head[1] = 99;
    memcpy( rec, head, 12 ); memcpy( rec + 12, "Card", 4 ); memset( rec + 16, 0, 4 );
    stored_record( base + 5, rec, 20 );
    for( i = 1; i <= 5; i++ ) {
        obj = _wpclsQueryObject( _WPObject, base + i );
        if( !obj ) refused++;
        else _wpUnlockObject( obj );
        sprintf( key, "%08lX", (unsigned long)( base + i ) );
        PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Objects", key, NULL, 0 );
    }
    check( "wpclsQueryObject: five broken records refused", refused == 5 );
    /* A file whose state EA is junk and whose .TYPE is cut short: a plain
     * data file, its type read as far as it holds. */
    make_file( "WPSJUNK.TXT", "junk" );
    wrp_wps_write_ea( "WPSJUNK.TXT", "WARPINE.WPSTATE", "\x57\x57\x50\x4F\1\0\0\0\xFF\xFF\xFF\x7F", 12 );
    wrp_wps_write_ea( "WPSJUNK.TXT", ".TYPE", "\xDF\xFF\0\0\x09\0", 6 );
    obj = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSJUNK.TXT" );
    check( "wpclsQueryObjectFromPath: junk state and type EAs give a plain data file",
           obj && _somIsA( obj, _WPDataFile ) && strlen( _wpQueryType( (WPFileSystem *)obj ) ) < 256 );
    if( obj ) { _wpUnlockObject( obj ); _wpDelete( obj, 0 ); }
    else DosDelete( "WPSJUNK.TXT" );
    /* A later Warpine's state (ADR-0252): a plain data file, whose state is
     * not written over when the object is saved. */
    make_file( "WPSNEWER.TXT", "newer" );
    wrp_wps_write_ea( "WPSNEWER.TXT", "WARPINE.WPSTATE", "\x57\x57\x50\x4F\2\0\0\0more", 12 );
    obj = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSNEWER.TXT" );
    saved = obj && _wpSaveImmediate( obj );
    ea = wrp_wps_read_ea( "WPSNEWER.TXT", "WARPINE.WPSTATE", &cb );
    check( "a later Warpine's state: a plain data file, its state left as it is",
           obj && _somIsA( obj, _WPDataFile ) && !saved && ea && cb == 12 && memcmp( ea, "\x57\x57\x50\x4F\2\0\0\0more", 12 ) == 0 );
    if( ea ) SOMFree( ea );
    if( obj ) { _wpUnlockObject( obj ); _wpDelete( obj, 0 ); }
    else DosDelete( "WPSNEWER.TXT" );
}

/* libwps's check of its shared state (wpsint.h; ADR-0191 rule 8). */
BOOL wrp_wps_check_invariants( char *why, ULONG cb );

/* Junk where libwps reads its own records back, from storage a program
 * can write (ADR-0191 rule 7): a folder's .ICONPOS EA and WrpWPS:Locations
 * records naming it. Each is refused or read up to the junk, nothing more. */
BOOL  wrp_wps_trash_object( WPObject *obj );
BOOL  wrp_wps_restore_object( WPObject *obj );
BOOL  wrp_wps_in_trash( WPObject *obj );

/* Several threads at once (ADR-0191 rule 8, round three): three threads
 * make, move between two folders and free objects together. Over the
 * checked libwps every change of a list is checked as it happens, so a
 * race that breaks one ends the program. */
static WPFolder *busy_a, *busy_b;
static volatile LONG busy_done;

static void APIENTRY busy_thread( ULONG_PTR n )
{
    int i;
    for( i = 0; i < 25; i++ ) {
        WPObject *card = _wpclsNew( _Card, "Busy", "TEXT=x", ( i + n ) & 1 ? busy_a : busy_b, FALSE );
        if( !card ) continue;
        _wpMoveObject( card, ( i + n ) & 1 ? busy_b : busy_a );
        /* Read again while the others move (round five): a file found by
         * its path before a move must not be listed here again. */
        _wpModifyFldrFlags( ( i + n ) & 1 ? busy_a : busy_b, 0, FOI_POPULATEDWITHALL | FOI_POPULATEDWITHFOLDERS );
        _wpPopulate( ( i + n ) & 1 ? busy_a : busy_b, 0, NULL, FALSE );
        _wpFree( card );
    }
    DosEnterCritSec();
    busy_done++;
    DosExitCritSec();
}

static void threads_checks( void )
{
    TID  t[3];
    BOOL ok[3];
    int  k, started = 0;
    char why[96];
    DosCreateDir( "WPSBUSYA", NULL );
    DosCreateDir( "WPSBUSYB", NULL );
    busy_a = _wpclsQueryFolder( _WPObject, "WPSBUSYA", FALSE );
    busy_b = _wpclsQueryFolder( _WPObject, "WPSBUSYB", FALSE );
    busy_done = 0;
    if( !busy_a || !busy_b ) { check( "threads: two folders", FALSE ); return; }
    for( k = 0; k < 3; k++ ) started += ( ok[k] = DosCreateThread( &t[k], busy_thread, k, 0, 65536 ) == NO_ERROR );
    for( k = 0; k < 3; k++ ) if( ok[k] ) DosWaitThread( &t[k], DCWW_WAIT );
    check( "threads: three threads made, moved and freed objects at once", started == 3 && busy_done == 3 );
    check( "threads: the lists hold after them", wrp_wps_check_invariants( why, sizeof( why ) ) );
}

/* Details views on two threads at once (round eight R6): libwps copies a
 * class's columns under its details lock, so each view gets WPFileSystem's
 * seven columns while another thread opens and closes views too; over the
 * checked libwps the lists are checked as they change. */
static WPFolder *details_folder[2];
static volatile LONG details_bad, details_opened;
/* The title each folder's last column has, and the number of columns. */
static const char *details_last[2] = { "Attributes", "Attributes" };
static ULONG details_count = 9;

static BOOL last_column_is( HWND cnr, const char *title )
{
    PFIELDINFO f = (PFIELDINFO)WinSendMsg( cnr, CM_QUERYDETAILFIELDINFO, 0, MPFROMSHORT( CMA_LAST ) );
    return( f && f != (PFIELDINFO)-1 && f->pTitleData && strcmp( (const char *)f->pTitleData, title ) == 0 );
}

static void APIENTRY details_opener( ULONG_PTR which )
{
    int i;
    for( i = 0; i < 10; i++ ) {
        HWND    view = _wpViewObject( details_folder[which], NULLHANDLE, OPEN_DETAILS, 0 );
        CNRINFO ci;
        BOOL    last = FALSE;
        memset( &ci, 0, sizeof( ci ) );
        if( view ) {
            HWND cnr = WinQueryWindow( WinWindowFromID( view, FID_CLIENT ), QW_TOP );
            WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMSHORT( sizeof( ci ) ) );
            last = last_column_is( cnr, details_last[which] );
        }
        DosEnterCritSec();
        if( view ) details_opened++;
        if( view && ( ci.cFields != details_count || !last ) ) details_bad++;
        DosExitCritSec();
        _wpClose( details_folder[which] );
    }
}

/* details_opener on a thread of its own, with its own message queue. */
static void APIENTRY details_on_a_thread( ULONG_PTR which )
{
    HAB hab2 = WinInitialize( 0 );
    HMQ hmq2 = WinCreateMsgQueue( hab2, 0 );
    details_opener( which );
    WinDestroyMsgQueue( hmq2 );
    WinTerminate( hab2 );
}

static void details_thread_checks( void )
{
    TID  t[2];
    BOOL ok[2];
    int  k, started = 0;
    char full[CCHMAXPATH];
    for( k = 0; k < 2; k++ ) {
        const char *name = k ? "WPSDETL2" : "WPSDETL1";
        DosCreateDir( name, NULL );
        DosQueryPathInfo( name, FIL_QUERYFULLNAME, full, sizeof( full ) );
        details_folder[k] = _wpclsQueryFolder( _WPObject, full, FALSE );
    }
    details_bad = details_opened = 0;
    if( !details_folder[0] || !details_folder[1] ) { check( "details thread: two folders", FALSE ); return; }
    for( k = 0; k < 2; k++ ) started += ( ok[k] = DosCreateThread( &t[k], details_on_a_thread, k, 0, 65536 ) == NO_ERROR );
    for( k = 0; k < 2; k++ ) if( ok[k] ) DosWaitThread( &t[k], DCWW_WAIT );
    check( "details thread: WPFileSystem's 9 columns in every view, two threads opening them at once",
           started == 2 && details_opened == 20 && details_bad == 0 );
    /* The columns of two of the program's classes, both children of Note,
     * whose static column each links its own behind (round fifty-two). */
    _wpSetFldrDetailsClass( details_folder[0], (M_WPObject *)SlipNewClass( 0, 0 ) );
    _wpSetFldrDetailsClass( details_folder[1], (M_WPObject *)StripNewClass( 0, 0 ) );
    details_last[0] = "Slip";
    details_last[1] = "Strip";
    details_count = 5;
    details_bad = details_opened = started = 0;
    for( k = 0; k < 2; k++ ) started += ( ok[k] = DosCreateThread( &t[k], details_on_a_thread, k, 0, 65536 ) == NO_ERROR );
    for( k = 0; k < 2; k++ ) if( ok[k] ) DosWaitThread( &t[k], DCWW_WAIT );
    check( "details thread: two sibling program classes' own columns, each in its own views",
           started == 2 && details_opened == 20 && details_bad == 0 );
}

/* libwps's lock over a class's question for its columns (wpsint.h). */
BOOL wrp_wps_lock_details( void );
void wrp_wps_unlock_details( BOOL locked );

static volatile BOOL details_got;

static void APIENTRY details_dying_thread( ULONG_PTR unused )
{
    (void)unused;
    wrp_wps_lock_details();
}

static void APIENTRY details_asking_thread( ULONG_PTR unused )
{
    (void)unused;
    details_got = wrp_wps_lock_details();
    wrp_wps_unlock_details( details_got );
}

/* Run `f` on a thread to its end. */
static void on_a_thread( PFNTHREAD f )
{
    TID t;
    if( DosCreateThread( &t, f, 0, 0, 65536 ) == NO_ERROR ) DosWaitThread( &t, DCWW_WAIT );
}

static void details_lock_checks( void )
{
    ULONG from, to;
    int   i;
    BOOL  mine;
    on_a_thread( details_dying_thread );
    mine = wrp_wps_lock_details();
    wrp_wps_unlock_details( mine );
    on_a_thread( details_asking_thread );
    check( "details lock: a holder that ended leaves it to the next, who gives it back", mine && details_got );
    /* A class whose every question waits on another thread's: the waits in
     * vain are bounded in all, not each time. */
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &from, sizeof( from ) );
    for( i = 0; i < 12; i++ ) {
        mine = wrp_wps_lock_details();
        on_a_thread( details_asking_thread );
        wrp_wps_unlock_details( mine );
    }
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &to, sizeof( to ) );
    check( "details lock: waited for in vain a few times, not at every question", mine && !details_got && to - from < 4500 );
}

/* A title's characters above 7 bits stay in the file's name. */
void wrp_wps_usable_name( char *name, ULONG cp );

static void usable_name_checks( void )
{
    char      sbcs[] = "Caf\x82: a|b\x01", dbcs[] = "\x83\x5C\x83\x7C|\\", utf8[] = "\xE3\x82\xBD?";
    WPFolder *dir;
    WPObject *file;
    wrp_wps_usable_name( sbcs, 437 );
    wrp_wps_usable_name( dbcs, 932 );
    wrp_wps_usable_name( utf8, 1208 );
    check( "file names: only what no name can have becomes '_', whole characters kept",
           strcmp( sbcs, "Caf\x82_ a_b_" ) == 0 && strcmp( dbcs, "\x83\x5C\x83\x7C__" ) == 0
           && strcmp( utf8, "\xE3\x82\xBD_" ) == 0 );
    DosCreateDir( "WPSNAME", NULL );
    dir = _wpclsQueryFolder( _WPObject, "WPSNAME", FALSE );
    file = dir ? _wpclsNew( _WPDataFile, "Caf\x82", "", dir, TRUE ) : NULL;
    check( "file names: a new file named by an accented title", file && exists( "WPSNAME\\Caf\x82" ) );
    check( "... and one renamed to it",
           file && _wpSetTitle( file, "\x82t\x82" ) && exists( "WPSNAME\\\x82t\x82" ) && !exists( "WPSNAME\\Caf\x82" ) );
    if( file ) { _wpUnlockObject( file ); _wpDelete( file, 0 ); }
    DosDeleteDir( "WPSNAME" );
}

/* wpFree waits for the locks other threads hold (ADR-0191 addendum
 * 2026-12-13): refused while another thread holds one past the wait, done
 * once it is given back; the caller's own lock does not keep it. */
static WPObject     *held;
static volatile LONG hold_state;

static void APIENTRY holding_thread( ULONG_PTR unused )
{
    (void)unused;
    _wpLockObject( held );
    hold_state = 1;
    while( hold_state != 2 ) DosSleep( 1 );
    _wpUnlockObject( held );
    hold_state = 3;
}

/* A lock given back by a thread that holds none (another thread took it). */
static void APIENTRY unlocking_thread( ULONG_PTR obj )
{
    _wpUnlockObject( (WPObject *)obj );
}

/* A folder's Find... (round six; ADR-0129 addendum): the search into the
 * "Find results" folder, as shadows; libwps' own entry points. */
WPFolder *wrp_wps_find( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG *found );
WPFolder *wrp_wps_find_within( WPFolder *in, const char *pattern, BOOL subfolders, ULONG max, ULONG maxFolders,
                               ULONG *found );
HWND      wrp_wps_find_dialog( WPFolder *folder );

/* The shadows in `f`, and whether one shadows an object titled `title`. */
static ULONG shadows_in( WPFolder *f, const char *title, BOOL *seen )
{
    WPObject *o;
    ULONG     n = 0;
    if( seen ) *seen = FALSE;
    _wpPopulate( f, 0, NULL, FALSE );
    for( o = _wpQueryContent( f, NULL, QC_FIRST ); o; o = _wpQueryContent( f, o, QC_NEXT ) ) {
        WPObject *of;
        if( !_somIsA( o, _WPShadow ) ) continue;
        n++;
        of = _wpQueryShadowedObject( (WPShadow *)o, FALSE );
        if( seen && of && title && strcmp( _wpQueryTitle( of ), title ) == 0 ) *seen = TRUE;
    }
    return( n );
}

static void find_checks( void )
{
    WPFolder *dir, *results;
    ULONG     found = 99;
    BOOL      seen;
    HWND      menu, dlg;
    char      text[32];
    DosCreateDir( "WPSFIND", NULL );
    DosCreateDir( "WPSFIND\\Sub", NULL );
    make_file( "WPSFIND\\alpha.txt", "a" );
    make_file( "WPSFIND\\beta.dat", "b" );
    make_file( "WPSFIND\\Sub\\gamma.txt", "c" );
    dir = _wpclsQueryFolder( _WPObject, "WPSFIND", FALSE );
    if( !dir ) { check( "find: a folder", FALSE ); return; }
    results = wrp_wps_find( dir, "*.txt", FALSE, 0, &found );
    check( "Find: *.txt in the folder only finds one", results && found == 1 );
    check( "... the results folder is titled Find results", results && strcmp( _wpQueryTitle( (WPObject *)results ), "Find results" ) == 0 );
    check( "... holding a shadow of alpha.txt", results && shadows_in( results, "alpha.txt", &seen ) == 1 && seen );
    results = wrp_wps_find( dir, "*.txt", TRUE, 0, &found );
    check( "Find: with sub-folders, two; the old results taken out",
           results && found == 2 && shadows_in( results, "gamma.txt", &seen ) == 2 && seen );
    results = wrp_wps_find_within( dir, "*.txt", TRUE, 0, 1, &found );
    check( "Find: a bound of one folder lists the folder alone", results && found == 1 );
    results = wrp_wps_find( dir, "*", TRUE, 2, &found );
    check( "Find: a bound of two stops at two", results && found == 2 && shadows_in( results, NULL, NULL ) == 2 );
    results = wrp_wps_find( dir, "*.none", TRUE, 0, &found );
    check( "Find: nothing found leaves the results empty", results && found == 0 && shadows_in( results, NULL, NULL ) == 0 );
    check( "Find: a pattern with a path is refused",
           !wrp_wps_find( dir, "..\\*", TRUE, 0, &found ) && found == 0 && !wrp_wps_find( dir, "", FALSE, 0, &found ) );
    {
        /* The results folder is never one of its own results (code
         * review 2026-12-14). */
        WPFolder *warpine = _wpclsQueryFolder( _WPObject, "C:\\WARPINE", FALSE );
        results = warpine ? wrp_wps_find( warpine, "FIND", FALSE, 0, &found ) : NULL;
        check( "Find: the results folder is not found in itself", results && found == 0 && shadows_in( results, NULL, NULL ) == 0 );
        if( warpine ) _wpUnlockObject( (WPObject *)warpine );
    }
    menu = _wpDisplayMenu( (WPObject *)dir, NULLHANDLE, NULLHANDLE, NULL, MENU_FOLDERPULLDOWN | MENU_NODISPLAY, 0 );
    text[0] = '\0';
    if( menu ) WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( WPMENUID_FIND, sizeof( text ) ), MPFROMP( text ) );
    check( "Find: the Folder pull-down has Find...", strcmp( text, "~Find..." ) == 0 );
    if( menu ) WinDestroyWindow( menu );
    dlg = wrp_wps_find_dialog( dir );
    check( "Find: its dialog opens", dlg != NULLHANDLE );
    if( dlg ) WinDestroyWindow( dlg );
}

static void free_wait_checks( void )
{
    WPFolder *here = _wpclsQueryFolder( _WPObject, "WPSBUSYA", FALSE );
    WPObject *card;
    TID       t;
    if( !here ) { check( "free waits: a folder", FALSE ); return; }
    held = _wpclsNew( _Card, "Held", "TEXT=x", here, FALSE );
    hold_state = 0;
    if( !held || DosCreateThread( &t, holding_thread, 0, 0, 65536 ) != NO_ERROR ) {
        check( "free waits: a card and a thread", FALSE );
        return;
    }
    while( hold_state != 1 ) DosSleep( 1 );
    check( "wpFree: refused while another thread holds a lock", !_wpFree( held ) );
    check( "... the object still works", strcmp( _wpQueryTitle( held ), "Held" ) == 0 );
    hold_state = 2;
    DosWaitThread( &t, DCWW_WAIT );
    check( "wpFree: done once the other thread gave its lock back", _wpFree( held ) );
    card = _wpclsNew( _Card, "Mine", "TEXT=x", here, TRUE );
    check( "wpFree: the caller's own lock does not keep it", card && _wpFree( card ) );

    /* A lock given back by another thread than took it comes off no
     * holder's count: the other holder still keeps the object (code
     * review, round five). */
    held = _wpclsNew( _Card, "Shared", "TEXT=x", here, FALSE );
    hold_state = 0;
    if( held && DosCreateThread( &t, holding_thread, 0, 0, 65536 ) == NO_ERROR ) {
        TID u;
        while( hold_state != 1 ) DosSleep( 1 );
        _wpLockObject( held );
        if( DosCreateThread( &u, unlocking_thread, (ULONG_PTR)held, 0, 65536 ) == NO_ERROR ) DosWaitThread( &u, DCWW_WAIT );
        check( "wpFree: a lock given back by another thread leaves the holder's", !_wpFree( held ) );
        hold_state = 2;
        DosWaitThread( &t, DCWW_WAIT );
        check( "... freed once no lock is left", _wpFree( held ) );
    } else {
        check( "free waits: a shared card and a thread", FALSE );
    }

    /* A refused free leaves the object findable (code review, round
     * five: it stayed marked as being freed). */
    DosCreateDir( "WPSKEEP", NULL );
    make_file( "WPSKEEP\\KEEP.TXT", "keep" );
    {
        WPFolder *keep = _wpclsQueryFolder( _WPObject, "WPSKEEP", FALSE );
        WPObject *file = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSKEEP\\KEEP.TXT" );
        WPFolder *again;
        if( file ) { _wpSetStyle( file, _wpQueryStyle( file ) | OBJSTYLE_NODELETE ); _wpUnlockObject( file ); }
        check( "wpFree: a folder whose contents refuse is kept", keep && file && !_wpFree( (WPObject *)keep ) );
        again = _wpclsQueryFolder( _WPObject, "WPSKEEP", FALSE );
        check( "... and found again", again == keep );
        if( file ) { _wpSetStyle( file, _wpQueryStyle( file ) & ~OBJSTYLE_NODELETE ); }
        if( keep ) check( "... and freed once they let it", _wpFree( (WPObject *)keep ) );
    }
}

static void junk_checks( void )
{
    static const unsigned char wrong_type[] = { 0xFD, 0xFF, 4, 0, 1, 2, 3, 4 };
    static const unsigned char too_long[] = { 0xFE, 0xFF, 200, 0, 1, 2, 3, 4 };
    static const unsigned char empty[] = { 0xFE, 0xFF, 0, 0 };
    /* An entry without its NUL. */
    static const unsigned char no_nul[] = { 0xFE, 0xFF, 12, 0, 1, 0, 0, 0, 2, 0, 0, 0, 'A', 'B', 'C', 'D' };
    /* "one" at (7, 9), then an entry cut short. */
    static const unsigned char cut[] = { 0xFE, 0xFF, 22, 0, 7, 0, 0, 0, 9, 0, 0, 0, 'o', 'n', 'e', 0,
                                         1, 0, 0, 0, 1, 0, 0, 0, 't', 'w' };
    static const struct { const char *key; ULONG size; } bad_locations[] = {
        { "ZZZZ", 4 },      /* not a handle */
        { "0002FFF0", 2 },  /* a value of the wrong size */
        { "0002FFF1", 4 },  /* no such object */
    };
    char      path[] = "C:\\WPSJUNK";
    WPFolder *folder;
    POINTL    pt;
    HOBJECT   h;
    unsigned  k;
    BOOL      ok;
    DosCreateDir( (PSZ)path, NULL );
    folder = (WPFolder *)_wpclsQueryObjectFromPath( _WPFileSystem, (PSZ)path );
    if( !folder || !_somIsA( folder, _WPFolder ) ) { check( "junk: a folder to spoil", FALSE ); return; }
    ok = TRUE;
    ok &= wrp_wps_write_ea( (PSZ)path, ".ICONPOS", wrong_type, sizeof( wrong_type ) ) && !_wpInitIconPosData( folder );
    ok &= wrp_wps_write_ea( (PSZ)path, ".ICONPOS", too_long, sizeof( too_long ) ) && !_wpInitIconPosData( folder );
    ok &= wrp_wps_write_ea( (PSZ)path, ".ICONPOS", empty, sizeof( empty ) ) && !_wpInitIconPosData( folder );
    ok &= wrp_wps_write_ea( (PSZ)path, ".ICONPOS", "\xFE", 1 ) && !_wpInitIconPosData( folder );
    check( ".ICONPOS: a wrong type, a size past the value, none and a cut header refused", ok );
    check( ".ICONPOS: an entry without its NUL is no entry",
           wrp_wps_write_ea( (PSZ)path, ".ICONPOS", no_nul, sizeof( no_nul ) ) && _wpInitIconPosData( folder )
           && !_wpQueryIconPosition( folder, "ABCD", &pt, NULL ) );
    check( ".ICONPOS: read up to an entry cut short",
           wrp_wps_write_ea( (PSZ)path, ".ICONPOS", cut, sizeof( cut ) ) && _wpInitIconPosData( folder )
           && _wpQueryIconPosition( folder, "one", &pt, NULL ) && pt.x == 7 && pt.y == 9
           && !_wpQueryIconPosition( folder, "tw", &pt, NULL ) );
    wrp_wps_write_ea( (PSZ)path, ".ICONPOS", NULL, 0 );
    _wpFreeIconPosData( folder );

    h = _wpQueryHandle( (WPObject *)folder );
    for( k = 0; k < sizeof( bad_locations ) / sizeof( bad_locations[0] ); k++ )
        PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Locations", (PSZ)bad_locations[k].key, &h, bad_locations[k].size );
    check( "WrpWPS:Locations: junk keys and values list nothing",
           h && _wpPopulate( folder, 0, NULL, FALSE ) && !_wpQueryContent( folder, NULL, QC_FIRST ) );
    for( k = 0; k < sizeof( bad_locations ) / sizeof( bad_locations[0] ); k++ )
        PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Locations", (PSZ)bad_locations[k].key, NULL, 0 );
    check( "junk: the folder deleted", _wpDelete( (WPObject *)folder, 0 ) == OK_DELETE );

    /* A program object's saved data: an environment without its NUL, a
     * string longer than any it keeps. Restored, nothing reads past them. */
    {
        char      longer[700];
        WPObject *prog = _wpclsNew( _WPProgram, "Junk program", "EXENAME=JUNK.EXE", NULL, FALSE );
        memset( longer, 'x', sizeof( longer ) - 1 );
        longer[sizeof( longer ) - 1] = '\0';
        check( "junk: a program's unterminated environment and overlong name restored",
               prog && _wpSaveData( prog, "WPProgram", 6, (PBYTE)"A=B", 3 ) && _wpSaveString( prog, "WPProgram", 3, longer )
               && _wpRestoreState( prog, 0 ) && strcmp( _wpQueryTitle( prog ), "Junk program" ) == 0 );
        if( prog ) _wpFree( prog );
    }

    /* A Trash Bin record cut short (WrpWPS:Trash, two words): the object
     * goes back to the desktop rather than to what a part names. */
    {
        WPFolder *home;
        WPObject *card;
        HOBJECT   h;
        char      key[9];
        DosCreateDir( "WPSJUNKT", NULL );
        home = _wpclsQueryFolder( _WPObject, "WPSJUNKT", FALSE );
        card = home ? _wpclsNew( _Card, "Junk card", "TEXT=x", home, FALSE ) : NULL;
        h = card ? _wpQueryHandle( card ) : NULLHANDLE;
        sprintf( key, "%08lX", (unsigned long)h );
        check( "junk: a trash record cut short restores to the desktop",
               card && wrp_wps_trash_object( card )
               && PrfWriteProfileData( HINI_USERPROFILE, "WrpWPS:Trash", key, "\x01\x02\x03", 3 )
               && wrp_wps_restore_object( card ) && !wrp_wps_in_trash( card )
               && _wpQueryFolder( card ) == _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE ) );
        if( card ) _wpFree( card );
    }

    /* A trashed file's WARPINE.TRASHORIGIN EA spoiled (round four): an
     * origin on another drive, then one climbing out with ".." and no NUL.
     * Restore refuses both; the file stays in the Trash Bin. */
    {
        char      here[CCHMAXPATH];
        ULONG     cb = sizeof( here );
        WPObject *file;
        BOOL      kept;
        make_file( "WPSJUNKO.TXT", "o" );
        file = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSJUNKO.TXT" );
        kept = file && wrp_wps_trash_object( file ) && _wpQueryRealName( (WPFileSystem *)file, here, &cb, TRUE );
        check( "junk: a trashed file's origin on another drive is refused",
               kept && wrp_wps_write_ea( here, "WARPINE.TRASHORIGIN", "Z:\\X\\WPSJUNKO.TXT", 18 )
               && !wrp_wps_restore_object( file ) && wrp_wps_in_trash( file ) );
        check( "junk: a trashed file's origin climbing out, unterminated, is refused",
               kept && wrp_wps_write_ea( here, "WARPINE.TRASHORIGIN", "C:\\..\\..\\ETC", 12 )
               && !wrp_wps_restore_object( file ) && wrp_wps_in_trash( file ) );
        if( file ) { _wpUnlockObject( file ); _wpDelete( file, 0 ); }
    }
}

/* The Trash Bin (ADR-0192): a file and an abstract object moved into it,
 * listed, restored where they came from, and the Trash Bin emptied. The
 * calls the menus make, from libwps (wpsint.h). */
BOOL  wrp_wps_trash_object( WPObject *obj );
BOOL  wrp_wps_restore_object( WPObject *obj );
BOOL  wrp_wps_in_trash( WPObject *obj );
ULONG wrp_wps_empty_trash( WPObject *bin, HWND owner, BOOL ask );
BOOL  wrp_wps_delete_from_menu( WPObject *obj, HWND owner );

static BOOL file_there( const char *path )
{
    FILESTATUS3 st;
    return( DosQueryPathInfo( (PSZ)path, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR );
}

static void pump( HAB hab );
static ULONG spooled( const char *pattern, ULONG *pages );

static void trash_checks( void )
{
    WPObject *file, *card, *bin;
    WPFolder *home;
    char      at[CCHMAXPATH];
    ULONG     cb = sizeof( at );
    make_file( "WPSTRASH.TXT", "trash me" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSTRASH.TXT" );
    if( !file ) { check( "trash: the file's object", FALSE ); return; }
    check( "trash: a file moved into drive C:'s Trash Bin", wrp_wps_trash_object( file ) && wrp_wps_in_trash( file )
           && !file_there( "WPSTRASH.TXT" ) && file_there( "C:\\Trash Bin\\WPSTRASH.TXT" ) );
    check( "trash: not twice", !wrp_wps_trash_object( file ) );
    check( "trash: restored where it came from", wrp_wps_restore_object( file ) && !wrp_wps_in_trash( file )
           && file_there( "WPSTRASH.TXT" ) && _wpQueryRealName( file, at, &cb, FALSE ) && strcmp( at, "WPSTRASH.TXT" ) == 0 );
    DosCreateDir( "WPSTRASHF", NULL );
    home = _wpclsQueryFolder( _WPObject, "WPSTRASHF", FALSE );
    card = home ? _wpclsNew( _Card, "Junk", "TEXT=x", home, FALSE ) : NULL;
    check( "trash: an abstract object moved in and restored to its folder",
           card && wrp_wps_trash_object( card ) && wrp_wps_in_trash( card )
           && wrp_wps_restore_object( card ) && !wrp_wps_in_trash( card ) && _wpQueryFolder( card ) == home );
    bin = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_TRASH>", FALSE );
    /* Code review 2026-12-12: an object moved out of the Trash Bin some
     * other way than Restore (a drag) is no longer in it, and emptying it
     * leaves the object alone. */
    {
        HOBJECT  hc = card ? _wpQueryHandle( card ) : NULLHANDLE;
        WPObject *again;
        check( "trash: an object dragged out is out of it, and Empty leaves it",
               card && home && wrp_wps_trash_object( card ) && _wpMoveObject( card, home ) && !wrp_wps_in_trash( card )
               && bin && ( wrp_wps_empty_trash( bin, NULLHANDLE, FALSE ), TRUE )
               && ( again = _wpclsQueryObject( _WPObject, hc ) ) == card && _wpQueryFolder( card ) == home
               && ( _wpUnlockObject( again ), TRUE ) );
    }
    /* A stored origin is untrusted: one leading elsewhere is refused. */
    make_file( "WPSORIG.TXT", "x" );
    {
        WPObject *o = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSORIG.TXT" );
        char      here[CCHMAXPATH];
        ULONG     ch = sizeof( here );
        static const char forged[] = "C:\\WPSTRASHF\\..\\..\\EVIL.TXT";
        check( "trash: a forged origin is not restored to",
               o && wrp_wps_trash_object( o ) && _wpQueryRealName( (WPFileSystem *)o, here, &ch, TRUE )
               && wrp_wps_write_ea( here, "WARPINE.TRASHORIGIN", forged, sizeof( forged ) )
               && !wrp_wps_restore_object( o ) && wrp_wps_in_trash( o ) );
        if( o ) _wpUnlockObject( o );
    }
    /* Delete never deletes unasked what it cannot move: the Trash Bin
     * itself, and an object whose style forbids moves when there is no
     * window to ask on. */
    check( "trash: the Trash Bin's own Delete does nothing", bin && !wrp_wps_delete_from_menu( bin, NULLHANDLE ) );
    if( card ) {
        _wpSetStyle( card, _wpQueryStyle( card ) | OBJSTYLE_NOMOVE );
        check( "trash: what cannot go there is not deleted unasked", !wrp_wps_delete_from_menu( card, NULLHANDLE )
               && _wpQueryFolder( card ) == home );
        _wpSetStyle( card, _wpQueryStyle( card ) & ~OBJSTYLE_NOMOVE );
    }
    check( "trash: emptied for good", bin && wrp_wps_trash_object( file ) && wrp_wps_empty_trash( bin, NULLHANDLE, FALSE ) >= 1
           && !file_there( "C:\\Trash Bin\\WPSTRASH.TXT" ) && !file_there( "WPSTRASH.TXT" ) );
    if( card ) _wpFree( card );
}

/* A program's own window as the source of a drag: what it was asked, and
 * what it answers. */
#define RENDER_AT_ONCE 2            /* done before it answers, as MADE2.TXT */
#define RENDER_LATER   3            /* kept for finish_later */
static struct {
    ULONG answer;                  /* to DM_RENDER, or a DRR_* value */
    int   renders, ends, taken, discards, prints;
    BOOL  got_file;                /* DM_ENDCONVERSATION said so */
    char  printer[64];
    PDRAGTRANSFER later[2];
    int   n_later;
} source;

/* The files the source was asked for and took its time with. */
static void finish_later( void )
{
    int i;
    for( i = 0; i < source.n_later; i++ ) {
        char          to[CCHMAXPATH];
        PDRAGTRANSFER t = source.later[i];
        DrgQueryStrName( t->hstrRenderToName, sizeof( to ), to );
        WinPostMsg( t->hwndClient, DM_RENDERCOMPLETE, MPFROMP( t ),
                    MPFROMSHORT( make_file( to, "made by its source" ) ? DMFL_RENDEROK : DMFL_RENDERFAIL ) );
    }
}

static MRESULT EXPENTRY source_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    char to[CCHMAXPATH];
    switch( msg ) {
    case DM_RENDER: {
        PDRAGTRANSFER t = (PDRAGTRANSFER)PVOIDFROMMP( mp1 );
        source.renders++;
        if( !source.answer ) return( (MRESULT)FALSE );
        DrgQueryStrName( t->hstrRenderToName, sizeof( to ), to );
        if( source.answer == RENDER_LATER ) {
            if( source.n_later == 2 ) return( (MRESULT)FALSE );
            source.later[source.n_later++] = t;
            return( (MRESULT)TRUE );
        }
        if( source.answer == RENDER_AT_ONCE ) {
            strcpy( strrchr( to, '\\' ) + 1, "MADE2.TXT" );
            DrgDeleteStrHandle( t->hstrRenderToName );
            t->hstrRenderToName = DrgAddStrHandle( to );
            make_file( to, "made by its source" );
            /* Of nothing that was asked; then the end, sent, not posted. */
            WinSendMsg( t->hwndClient, DM_RENDERCOMPLETE, MPFROMP( &source ), MPFROMSHORT( DMFL_RENDEROK ) );
            WinSendMsg( t->hwndClient, DM_RENDERCOMPLETE, MPFROMP( t ), MPFROMSHORT( DMFL_RENDEROK ) );
            return( (MRESULT)FALSE );
        }
        WinPostMsg( t->hwndClient, DM_RENDERCOMPLETE, MPFROMP( t ),
                    MPFROMSHORT( make_file( to, "made by its source" ) ? DMFL_RENDEROK : DMFL_RENDERFAIL ) );
        return( (MRESULT)TRUE );
    }
    case DM_ENDCONVERSATION:
        source.ends++;
        source.got_file = LONGFROMMP( mp2 ) == DMFL_TARGETSUCCESSFUL;
        if( source.got_file ) source.taken++;
        return( 0 );
    case DM_DISCARDOBJECT:
        source.discards++;
        return( MRFROMLONG( source.answer ) );
    case DM_PRINTOBJECT:
        source.prints++;
        source.printer[0] = '\0';
        strncat( source.printer, ( (PPRINTDEST)PVOIDFROMMP( mp2 ) )->pszPrinter, sizeof( source.printer ) - 1 );
        return( MRFROMLONG( source.answer ) );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* One item dragged from `from`: its mechanisms, the name its source gives
 * it or NULL, and the name it suggests. */
static PDRAGINFO drag_of( HWND from, const char *rmf, const char *dir, const char *name, const char *suggested )
{
    PDRAGINFO pdi = DrgAllocDraginfo( 1 );
    DRAGITEM  it;
    if( !pdi ) return( NULL );
    memset( &it, 0, sizeof( it ) );
    it.hwndItem = from;
    it.ulItemID = 7;
    it.hstrType = DrgAddStrHandle( "Plain Text" );
    it.hstrRMF = DrgAddStrHandle( rmf );
    if( dir ) it.hstrContainerName = DrgAddStrHandle( dir );
    if( name ) it.hstrSourceName = DrgAddStrHandle( name );
    if( suggested ) it.hstrTargetName = DrgAddStrHandle( suggested );
    it.fsSupportedOps = DO_MOVEABLE | DO_COPYABLE;
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    pdi->hwndSource = from;
    pdi->usOperation = DO_COPY;
    return( pdi );
}

static void drag_done( PDRAGINFO pdi )
{
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
}

static USHORT over( WPObject *target, PDRAGINFO pdi )
{
    return( SHORT1FROMMR( _wpDragOver( target, NULLHANDLE, pdi ) ) );
}

static LONG dropped( WPObject *target, PDRAGINFO pdi )
{
    return( (LONG)LONGFROMMR( _wpDrop( target, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) );
}

/* A folder asks for a file that is not there yet (DM_RENDER). */
static void folder_asks_source( HAB hab, HWND from )
{
    WPObject *to, *made;
    PDRAGINFO pdi;
    int       i;
    DosCreateDir( "WPSMADE", NULL );
    to = (WPObject *)_wpclsQueryFolder( _WPObject, "WPSMADE", FALSE );
    pdi = drag_of( from, "<DRM_OS2FILE,DRF_TEXT>", NULL, NULL, "MADE.TXT" );
    if( !to || !pdi ) { check( "a file its source makes: a folder, a drag", FALSE ); return; }
    check( "a file its source makes: a folder takes it", over( to, pdi ) == DOR_DROP );
    pdi->usOperation = DO_LINK;
    check( "... but makes no shadow of it", over( to, pdi ) == DOR_NODROPOP );
    pdi->usOperation = DO_COPY;
    source.answer = TRUE;
    check( "... dropped, the source is asked for it", dropped( to, pdi ) == RC_DROP_RENDERING && source.renders == 1 );
    for( i = 0; i < 40 && !source.ends; i++ ) { pump( hab ); DosSleep( 25 ); }
    made = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSMADE\\MADE.TXT" );
    check( "... made in the folder, an object of it, the source told", file_size( "WPSMADE\\MADE.TXT" ) == 18 && made
           && _wpQueryFolder( made ) == (WPFolder *)to && source.ends == 1 && source.got_file );
    if( made ) _wpUnlockObject( made );
    /* Dropped once more, with the first one changed meanwhile. */
    make_file( "WPSMADE\\MADE.TXT", "mine" );
    source.ends = source.renders = 0;
    dropped( to, pdi );
    for( i = 0; i < 40 && !source.ends; i++ ) { pump( hab ); DosSleep( 25 ); }
    check( "... made under a name of its own where the folder has one", source.renders == 1 && source.got_file
           && file_size( "WPSMADE\\MADE.TXT" ) == 4 && file_size( "WPSMADE\\MADE (2).TXT" ) == 18 );
    /* Two of one name, the first not there yet as the second is asked for. */
    source.answer = RENDER_LATER;
    source.ends = source.taken = 0;
    dropped( to, pdi );
    dropped( to, pdi );
    finish_later();
    for( i = 0; i < 40 && source.ends < 2; i++ ) { pump( hab ); DosSleep( 25 ); }
    check( "... two on their way at once have a name each", source.taken == 2
           && file_size( "WPSMADE\\MADE (3).TXT" ) == 18 && file_size( "WPSMADE\\MADE (4).TXT" ) == 18 );
    source.renders = 1;
    source.answer = RENDER_AT_ONCE;
    source.ends = 0;
    check( "... a source may be done before it answers", dropped( to, pdi ) == RC_DROP_RENDERING && source.renders == 2 );
    for( i = 0; i < 40 && !source.ends; i++ ) { pump( hab ); DosSleep( 25 ); }
    made = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSMADE\\MADE2.TXT" );
    check( "... and name the file itself", made && _wpQueryFolder( made ) == (WPFolder *)to && source.ends == 1 && source.got_file );
    if( made ) _wpUnlockObject( made );
    source.answer = FALSE;
    check( "... and refused when the source makes none", dropped( to, pdi ) == RC_DROP_ERROR && source.renders == 3 );
    drag_done( pdi );
    pdi = drag_of( from, "<DRM_OS2FILE,DRF_TEXT>", NULL, NULL, "..\\OUT.TXT" );
    source.answer = TRUE;
    check( "... or suggests a path, not a name", pdi && dropped( to, pdi ) == RC_DROP_ERROR && source.renders == 3 && !exists( "OUT.TXT" ) );
    if( pdi ) drag_done( pdi );
}

/* A drop in a folder's view: the source hears of every item, whether it
 * was taken, refused or not reached. */
static void view_tells_source( HAB hab, HWND from )
{
    WPObject   *to = (WPObject *)_wpclsQueryFolder( _WPObject, "WPSMADE", FALSE );
    HWND        view = to ? _wpOpen( to, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    PDRAGINFO   pdi = DrgAllocDraginfo( 3 );
    CNRDRAGINFO cdi;
    char        here[CCHMAXPATH];
    ULONG       i;
    DosQueryPathInfo( ".", FIL_QUERYFULLNAME, here, sizeof( here ) );
    if( here[strlen( here ) - 1] != '\\' ) strcat( here, "\\" );
    make_file( "DROPONE.TXT", "one" );
    if( !view || !pdi ) { check( "a view's drop: a view, a drag", FALSE ); return; }
    for( i = 0; i < 3; i++ ) {
        static const char *const names[] = { "DROPONE.TXT", "NO_SUCH.TXT", "DROPONE.TXT" };
        PDRAGINFO one = drag_of( from, "<DRM_OS2FILE,DRF_TEXT>", here, names[i], names[i] );
        DRAGITEM  it;
        DrgQueryDragitem( one, sizeof( it ), &it, 0 );
        DrgSetDragitem( pdi, &it, sizeof( it ), i );
        DrgFreeDraginfo( one );
    }
    pdi->hwndSource = from;
    pdi->usOperation = DO_COPY;
    source.ends = source.taken = 0;
    cdi.pDragInfo = pdi;
    cdi.pRecord = NULL;
    WinSendMsg( WinWindowFromID( view, FID_CLIENT ), WM_CONTROL, MPFROM2SHORT( 1, CN_DROP ), MPFROMP( &cdi ) );
    for( i = 0; i < 40 && source.ends < 3; i++ ) { pump( hab ); DosSleep( 25 ); }
    check( "a view's drop: the source hears of each item", source.ends == 3 && source.taken == 1 && exists( "WPSMADE\\DROPONE.TXT" ) );
    WinSendMsg( WinWindowFromID( view, FID_CLIENT ), WM_CLOSE, 0, 0 );
}

/* The Trash Bin asks the source to discard what it dragged. */
static void trash_asks_source( HWND from )
{
    WPObject *bin = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_TRASH>", FALSE );
    PDRAGINFO pdi = drag_of( from, "<DRM_DISCARD,DRF_UNKNOWN>", NULL, "a record", NULL );
    if( !bin || !pdi ) { check( "discard: a Trash Bin, a drag", FALSE ); return; }
    check( "discard: the Trash Bin takes what its source discards", over( bin, pdi ) == DOR_DROP );
    source.answer = DRR_SOURCE;
    check( "... and asks it, for all items at once", dropped( bin, pdi ) == RC_DROP_DROPCOMPLETE && source.discards == 1 );
    source.answer = DRR_ABORT;
    check( "... a source may stop it", dropped( bin, pdi ) == RC_DROP_ERROR && source.discards == 2 );
    source.answer = DRR_TARGET;
    check( "... or leave it to the Trash Bin, which has no object here", dropped( bin, pdi ) == RC_DROP_ERROR && source.discards == 3 );
    drag_done( pdi );
}

/* The printer asks the source to print, or prints the object itself. */
static void printer_asks_source( HWND from )
{
    WPObject *printer, *other;
    PDRAGINFO pdi = drag_of( from, "<DRM_PRINT,DRF_UNKNOWN>", NULL, "a record", NULL );
    char      here[CCHMAXPATH];
    ULONG     pages;
    WPPrinterNewClass( WPPrinter_MajorVersion, WPPrinter_MinorVersion );
    printer = (WPObject *)_wpclsNew( _WPPrinter, "Printer", "", NULL, FALSE );
    if( !printer || !pdi ) { check( "printer: an object, a drag", FALSE ); return; }
    check( "printer: it takes what prints itself", over( printer, pdi ) == DOR_DROP );
    source.answer = DRR_SOURCE;
    check( "... and gives its source the printer", dropped( printer, pdi ) == RC_DROP_ITEMCOMPLETE && source.prints == 1
           && strcmp( source.printer, "PDF" ) == 0 );
    source.answer = DRR_ABORT;
    check( "... which may stop it", dropped( printer, pdi ) == RC_DROP_ERROR && source.prints == 2 );
    drag_done( pdi );
    DosQueryPathInfo( ".", FIL_QUERYFULLNAME, here, sizeof( here ) );
    if( here[strlen( here ) - 1] != '\\' ) strcat( here, "\\" );
    make_file( "DROPPRT.TXT", "one line\r\n" );
    make_file( "DROPPRT.CBL", "no text" );
    pdi = drag_of( from, "<DRM_OS2FILE,DRF_TEXT>", here, "DROPPRT.TXT", NULL );
    check( "... a text file dropped on it is printed", pdi && over( printer, pdi ) == DOR_DROP
           && dropped( printer, pdi ) == RC_DROP_ITEMCOMPLETE && spooled( "C:\\SPOOL\\DROPPRT_TXT-*.PDF", &pages ) == 1 && source.prints == 2 );
    if( pdi ) drag_done( pdi );
    pdi = drag_of( from, "<DRM_OS2FILE,DRF_UNKNOWN>", here, "DROPPRT.CBL", NULL );
    other = _wpclsQueryObjectFromPath( _WPFileSystem, "DROPPRT.CBL" );
    if( other ) _wpSetType( (WPFileSystem *)other, "COBOL Code", NULL );
    check( "... a file with no Print is not taken", pdi && other && over( printer, pdi ) == DOR_NODROP );
    if( other ) _wpUnlockObject( other );
    if( pdi ) drag_done( pdi );
    _wpFree( printer );
}

static void source_checks( void )
{
    HAB  hab = WinInitialize( 0 );
    HMQ  hmq = WinCreateMsgQueue( hab, 0 );
    HWND from;
    WinRegisterClass( hab, "DragSource", source_proc, 0, 0 );
    from = WinCreateWindow( HWND_DESKTOP, "DragSource", "", 0, 0, 0, 10, 10, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    if( from ) {
        folder_asks_source( hab, from );
        view_tells_source( hab, from );
        trash_asks_source( from );
        printer_asks_source( from );
        WinDestroyWindow( from );
    } else check( "a drag's source", FALSE );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* The LaunchPad (ADR-0192): buttons set up by OBJECTS=, added, not
 * twice, removed. */
/* The LaunchPad bar's client of `bar`, and where things are on it (its
 * layout, wplaunch.c: a 10-pel grip, 44-pel buttons, an 8-pel strip of
 * drawers' arrows above them). */
#define LP_GRIP_CX   10
#define LP_BUTTON_CX 44
#define LP_BUTTON_CY 44
static HWND lp_client( HWND bar ) { return( WinWindowFromID( bar, FID_CLIENT ) ); }

/* The open drawer's frame (its client of class WrpLaunchPadDrawer), or
 * NULLHANDLE. */
static HWND open_drawer( void )
{
    HENUM e = WinBeginEnumWindows( HWND_DESKTOP );
    HWND  w, found = NULLHANDLE;
    char  cls[32];
    while( !found && ( w = WinGetNextWindow( e ) ) != NULLHANDLE ) {
        HWND c = WinWindowFromID( w, FID_CLIENT );
        if( c && WinQueryClassName( c, sizeof( cls ), cls ) && strcmp( cls, "WrpLaunchPadDrawer" ) == 0 ) found = w;
    }
    WinEndEnumWindows( e );
    return( found );
}

/* A DM_DROP of `obj` on the bar's client at client point (x, y). */
static void drop_on_bar( HWND client, WPObject *obj, LONG x, LONG y, BOOL over_only, MRESULT *over )
{
    PDRAGINFO pdi = DrgAllocDraginfo( 1 );
    DRAGITEM  it;
    POINTL    p;
    if( !pdi ) return;
    memset( &it, 0, sizeof( it ) );
    _wpFormatDragItem( obj, &it );
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    pdi->hwndSource = NULLHANDLE;
    pdi->usOperation = DO_DEFAULT;
    p.x = x;
    p.y = y;
    WinMapWindowPoints( client, HWND_DESKTOP, &p, 1 );
    pdi->xDrop = (SHORT)p.x;
    pdi->yDrop = (SHORT)p.y;
    if( over ) *over = WinSendMsg( client, DM_DRAGOVER, MPFROMP( pdi ), 0 );
    if( !over_only ) WinSendMsg( client, DM_DROP, MPFROMP( pdi ), 0 );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
}

/* The bar's refresh, made as its timer makes it: whether it had something
 * to paint, painted then. */
static BOOL bar_repaints( HWND client )
{
    RECTL r;
    BOOL  owed;
    WinSendMsg( client, WM_TIMER, MPFROMSHORT( 1 ), 0 );
    owed = WinQueryUpdateRect( client, &r );
    /* Sent, as no message loop runs here (WinUpdateWindow passes over a
     * client made without WS_VISIBLE). */
    if( owed ) WinSendMsg( client, WM_PAINT, 0, 0 );
    return( owed );
}

/* The same, tried for two seconds: the session's switch list hears of an
 * entry a moment after the call. */
static BOOL bar_repaints_soon( HWND client )
{
    int i;
    for( i = 0; i < 40; i++ ) {
        if( bar_repaints( client ) ) return( TRUE );
        DosSleep( 50 );
    }
    return( FALSE );
}

/* The colour of the first button's mark of a running program. */
static LONG bar_mark( HWND client )
{
    POINTL p = { LP_GRIP_CX + LP_BUTTON_CX / 2, 2 };
    HPS    hps = WinGetPS( client );
    LONG   c = GpiQueryPel( hps, &p );
    WinReleasePS( hps );
    return( c );
}

/* A program's button is marked while the program runs, and an idle bar
 * paints nothing. */
static void launchpad_mark( HAB hab, HWND client, WPObject *prog )
{
    SWCNTRL sw;
    HSWITCH entry;
    LONG    idle;
    WinSendMsg( client, WM_PAINT, 0, 0 );
    check( "launchpad: with nothing changed its refresh paints nothing", !bar_repaints( client ) );
    idle = bar_mark( client );
    memset( &sw, 0, sizeof( sw ) );
    sw.hwnd = WinQueryWindow( client, QW_PARENT );
    WinQueryWindowProcess( client, &sw.idProcess, NULL );
    sw.uchVisibility = SWL_VISIBLE;
    sw.fbJump = SWL_JUMPABLE;
    strncpy( sw.szSwtitle, _wpQueryTitle( prog ), sizeof( sw.szSwtitle ) - 1 );
    entry = WinCreateSwitchEntry( hab, &sw );
    check( "... a program that starts is marked at the next", entry && bar_repaints_soon( client ) && bar_mark( client ) != idle );
    check( "... once", !bar_repaints( client ) );
    WinRemoveSwitchEntry( entry );
    check( "... and one that ended no more", bar_repaints_soon( client ) && bar_mark( client ) == idle );
}

/* A file dropped on a program object's LaunchPad button starts the
 * program with it (round six), as a drop on the program object does. */
static void launchpad_program_drop( HAB hab, WPObject *prog )
{
    WPLaunchPad *lp = (WPLaunchPad *)_wpclsNew( _WPLaunchPad, "Pad of a program", "", NULL, FALSE );
    WPObject    *file;
    HWND         bar, client;
    MRESULT      over = 0;
    make_file( "DROP ME.TXT", "x" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "DROP ME.TXT" );
    if( !lp || !file || !_wpAddToLaunchPad( lp, prog ) ) { check( "launchpad drop: a pad, a file, a button", FALSE ); return; }
    bar = _wpViewObject( (WPObject *)lp, NULLHANDLE, OPEN_CONTENTS, 0 );
    client = bar ? lp_client( bar ) : NULLHANDLE;
    drop_on_bar( client, file, LP_GRIP_CX + LP_BUTTON_CX / 2, LP_BUTTON_CY / 2, FALSE, &over );
    check( "launchpad: a program's button takes a file", SHORT1FROMMR( over ) == DOR_DROP );
    wait_for_runs( hab, prog );
    check( "... dropped there, the program started with it", file_size( "DROP ME.TXT" ) == 7 );
    check( "... and no button was added for the file", _wpQueryLaunchPadObjects( lp, NULL, 0 ) == 1 );
    launchpad_mark( hab, client, prog );
    {
        /* An object the program refuses (not a file): the bar takes it,
         * a button of its own (code review 2026-12-14). */
        WPObject *card = (WPObject *)_wpclsNew( _Card, "Dropped card", "OBJECTID=<WPS_TEST_DROPPED>", NULL, FALSE );
        over = 0;
        /* Dragged from a window of this process: an object that is no
         * file is named by itself (DRM_OBJECT), as a folder view drags it. */
        if( card ) {
            PDRAGINFO pdi = DrgAllocDraginfo( 1 );
            DRAGITEM  it;
            POINTL    p = { LP_GRIP_CX + LP_BUTTON_CX / 2, LP_BUTTON_CY / 2 };
            if( pdi ) {
                memset( &it, 0, sizeof( it ) );
                _wpFormatDragItem( card, &it );
                DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
                pdi->hwndSource = client;
                pdi->usOperation = DO_DEFAULT;
                WinMapWindowPoints( client, HWND_DESKTOP, &p, 1 );
                pdi->xDrop = (SHORT)p.x;
                pdi->yDrop = (SHORT)p.y;
                over = WinSendMsg( client, DM_DRAGOVER, MPFROMP( pdi ), 0 );
                WinSendMsg( client, DM_DROP, MPFROMP( pdi ), 0 );
                DrgDeleteDraginfoStrHandles( pdi );
                DrgFreeDraginfo( pdi );
            }
        }
        check( "launchpad: an object a program's button refuses gets a button of its own",
               card && SHORT1FROMMR( over ) == DOR_DROP && _wpQueryLaunchPadObjects( lp, NULL, 0 ) == 2 );
        if( card ) _wpFree( card );
    }
    _wpUnlockObject( file );
    _wpDelete( file, 0 );
    _wpFree( (WPObject *)lp );
}

static void launchpad_checks( void )
{
    WPLaunchPad *lp;
    WPObject    *drives = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_DRIVES>", FALSE );
    ULONG        h[4];
    WPLaunchPadNewClass( WPLaunchPad_MajorVersion, WPLaunchPad_MinorVersion );
    lp = (WPLaunchPad *)_wpclsNew( _WPLaunchPad, "Pad", "OBJECTS=<WP_TRASH>", NULL, FALSE );
    if( !lp ) { check( "launchpad: made", FALSE ); return; }
    check( "launchpad: OBJECTS= sets its buttons", _wpQueryLaunchPadObjects( lp, h, 4 ) == 1 && h[0] == WinQueryObject( "<WP_TRASH>" ) );
    check( "launchpad: a button added at the end", drives && _wpAddToLaunchPad( lp, drives )
           && _wpQueryLaunchPadObjects( lp, h, 4 ) == 2 && h[1] == _wpQueryHandle( drives ) );
    check( "launchpad: not twice", !_wpAddToLaunchPad( lp, drives ) );
    check( "launchpad: removed", _wpRemoveFromLaunchPad( lp, 0 ) && _wpQueryLaunchPadObjects( lp, h, 4 ) == 1
           && h[0] == _wpQueryHandle( drives ) && !_wpRemoveFromLaunchPad( lp, 5 ) );
    /* Drawers (round six): a button's column of objects. */
    {
        WPObject *trash = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_TRASH>", FALSE );
        WPObject *desk = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
        HAB       hab = WinQueryAnchorBlock( HWND_DESKTOP );
        HWND      bar, client, drawer;
        check( "drawer: an object added to button 0's drawer", trash && _wpAddToDrawer( lp, 0, trash )
               && _wpQueryDrawerObjects( lp, 0, h, 4 ) == 1 && h[0] == _wpQueryHandle( trash ) );
        check( "drawer: not twice, nor to a button that is none, nor itself",
               !_wpAddToDrawer( lp, 0, trash ) && !_wpAddToDrawer( lp, 3, trash ) && !_wpAddToDrawer( lp, 0, (WPObject *)lp ) );
        {
            /* Its record: the version (1), then button 0's count and handle. */
            ULONG rec[8], cb = sizeof( rec );
            check( "drawer: kept with the state", _wpSaveState( (WPObject *)lp )
                   && _wpRestoreData( (WPObject *)lp, "WPLaunchPad", 3, (PBYTE)rec, &cb ) && cb == 3 * sizeof( ULONG )
                   && rec[0] == 1 && rec[1] == 1 && rec[2] == _wpQueryHandle( trash ) );
            check( "... and read back", _wpRestoreState( (WPObject *)lp, 0 )
                   && _wpQueryDrawerObjects( lp, 0, h, 4 ) == 1 && h[0] == _wpQueryHandle( trash ) );
            check( "drawer: an object taken out", _wpAddToDrawer( lp, 0, drives ) && _wpRemoveFromDrawer( lp, 0, 1 )
                   && _wpQueryDrawerObjects( lp, 0, NULL, 0 ) == 1 && !_wpRemoveFromDrawer( lp, 0, 4 ) );
        }
        bar = _wpViewObject( (WPObject *)lp, NULLHANDLE, OPEN_CONTENTS, 0 );
        client = bar ? lp_client( bar ) : NULLHANDLE;
        /* A click on the button's arrow opens its drawer above it; Esc
         * closes it. */
        WinSendMsg( client, WM_BUTTON1UP, MPFROM2SHORT( LP_GRIP_CX + LP_BUTTON_CX / 2, LP_BUTTON_CY + 2 ), 0 );
        drawer = open_drawer();
        check( "drawer: its arrow opens it", drawer != NULLHANDLE );
        if( drawer ) {
            SWP sd, sb;
            WinQueryWindowPos( drawer, &sd );
            WinQueryWindowPos( bar, &sb );
            check( "... above the bar", sd.y >= sb.y + sb.cy - 2 );
            WinSendMsg( WinWindowFromID( drawer, FID_CLIENT ), WM_CHAR, MPFROMSH2CH( KC_VIRTUALKEY, 1, 0 ), MPFROM2SHORT( 0, VK_ESC ) );
            check( "... Esc closes it", !WinIsWindow( hab, drawer ) && open_drawer() == NULLHANDLE );
        }
        /* An object dropped on the arrow goes into the drawer. */
        if( desk ) drop_on_bar( client, desk, LP_GRIP_CX + LP_BUTTON_CX / 2, LP_BUTTON_CY + 2, FALSE, NULL );
        check( "drawer: an object dropped on its arrow goes in it", desk && _wpQueryDrawerObjects( lp, 0, h, 4 ) == 2
               && h[1] == _wpQueryHandle( desk ) && _wpQueryLaunchPadObjects( lp, NULL, 0 ) == 1 );
        if( bar ) WinDestroyWindow( bar );
        /* Junk drawer records: another version, a count past a drawer's
         * size; each reads no drawer. */
        {
            ULONG bad[3] = { 9, 1, 0 }, big[3] = { 1, 200, 0 };
            check( "drawer junk: another version and a huge count read nothing",
                   _wpSaveData( (WPObject *)lp, "WPLaunchPad", 3, (PBYTE)bad, sizeof( bad ) )
                   && _wpRestoreState( (WPObject *)lp, 0 ) && _wpQueryDrawerObjects( lp, 0, NULL, 0 ) == 0
                   && _wpSaveData( (WPObject *)lp, "WPLaunchPad", 3, (PBYTE)big, sizeof( big ) )
                   && _wpRestoreState( (WPObject *)lp, 0 ) && _wpQueryDrawerObjects( lp, 0, NULL, 0 ) == 0 );
        }
        if( trash ) _wpUnlockObject( trash );
        if( desk ) _wpUnlockObject( desk );
    }
    /* Junk saved data (round three; stored data is untrusted, ADR-0191):
     * a handle list of an odd size naming no object, a position cut
     * short. Restored, the bar holds the one whole handle and shows it
     * without an object behind it; the position is left alone. */
    {
        static const unsigned char odd[7] = { 1, 2, 3, 4, 5, 6, 7 };
        LONG  cut = 5;
        HAB   hab = WinQueryAnchorBlock( HWND_DESKTOP );
        HWND  bar;
        check( "launchpad junk: an odd-sized handle list and a cut position restored",
               _wpSaveData( (WPObject *)lp, "WPLaunchPad", 1, (PBYTE)odd, sizeof( odd ) )
               && _wpSaveData( (WPObject *)lp, "WPLaunchPad", 2, (PBYTE)&cut, sizeof( cut ) )
               && _wpRestoreState( (WPObject *)lp, 0 ) && _wpQueryLaunchPadObjects( lp, h, 4 ) == 1 );
        bar = _wpViewObject( (WPObject *)lp, NULLHANDLE, OPEN_CONTENTS, 0 );
        if( bar ) WinUpdateWindow( bar );
        check( "launchpad junk: its bar shows a button of no object", bar && WinIsWindow( hab, bar ) );
        /* The bar is an open view (round four): listed in the object's
         * use list, and wpClose closes it rather than ending the program. */
        check( "launchpad: its bar is an open view", _wpFindUseItem( (WPObject *)lp, USAGE_OPENVIEW, NULL ) != NULL );
        _wpClose( (WPObject *)lp );
        check( "launchpad: wpClose closes its bar", bar && !WinIsWindow( hab, bar )
               && _wpFindUseItem( (WPObject *)lp, USAGE_OPENVIEW, NULL ) == NULL );
    }
    _wpFree( (WPObject *)lp );
}

/* A program's own DosMove: the file handles follow the file, and a
 * directory's the files in it (the host keeps the map). */
static void dos_move_checks( void )
{
    char    fq[CCHMAXPATH], moved[CCHMAXPATH], back[CCHMAXPATH];
    HOBJECT h, hd;
    DosCreateDir( "WPSMOVE", NULL );
    DosCreateDir( "WPSMOVE\\D", NULL );
    make_file( "WPSMOVE\\one.txt", "1" );
    make_file( "WPSMOVE\\D\\two.txt", "2" );
    DosQueryPathInfo( "WPSMOVE\\one.txt", FIL_QUERYFULLNAME, fq, sizeof( fq ) );
    h = WinQueryObject( fq );
    DosQueryPathInfo( "WPSMOVE\\D\\two.txt", FIL_QUERYFULLNAME, fq, sizeof( fq ) );
    hd = WinQueryObject( fq );
    DosQueryPathInfo( "WPSMOVE\\Uno.txt", FIL_QUERYFULLNAME, moved, sizeof( moved ) );
    back[0] = '\0';
    check( "DosMove: a file's handle follows it", h != NULLHANDLE && DosMove( "WPSMOVE\\one.txt", "WPSMOVE\\Uno.txt" ) == NO_ERROR
           && WinQueryObjectPath( h, back, sizeof( back ) ) && strcmp( back, moved ) == 0 );
    check( "... the new name gives the same handle", WinQueryObject( moved ) == h );
    DosQueryPathInfo( "WPSMOVE\\E\\two.txt", FIL_QUERYFULLNAME, moved, sizeof( moved ) );
    back[0] = '\0';
    check( "DosMove: a directory's files' handles follow it", hd != NULLHANDLE && DosMove( "WPSMOVE\\D", "WPSMOVE\\E" ) == NO_ERROR
           && WinQueryObjectPath( hd, back, sizeof( back ) ) && strcmp( back, moved ) == 0 );
    check( "... the new name gives the same handle", WinQueryObject( moved ) == hd );
    DosDelete( "WPSMOVE\\E\\two.txt" );
    DosDeleteDir( "WPSMOVE\\E" );
    DosDelete( "WPSMOVE\\Uno.txt" );
    DosDeleteDir( "WPSMOVE" );
}

/* "save": a Card stored for a later process. */
/* The record of `obj` in container `cnr`, if it has one there. */
static PMINIRECORDCORE record_of( HWND cnr, WPObject *obj )
{
    PMINIRECORDCORE rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
    while( rec && rec != (PMINIRECORDCORE)-1 ) {
        if( *(WPObject **)( rec + 1 ) == obj ) return( rec );
        rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) );
    }
    return( NULL );
}

/* libwps's drag of a view's records (its wpsint.h). */
PDRAGINFO wrp_wps_view_draginfo( HWND cnr, PMINIRECORDCORE rec );

/* Drag and drop: wpFormatDragItem, a folder's wpDragOver / wpDrop, and a
 * folder view's CN_DRAGOVER / CN_DROP placing the dropped object. */
static void drag_checks( void )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    WPFolder *a, *b;
    WPObject *file, *two;
    HWND      fa, fb, ca, cb, cnra, cnrb;
    PDRAGINFO pdi;
    DRAGITEM  it;
    char      name[CCHMAXPATH];
    MRESULT   mr;

    DosCreateDir( "WPSDRAG", NULL );
    DosCreateDir( "WPSDRAG\\A", NULL );
    DosCreateDir( "WPSDRAG\\B", NULL );
    make_file( "WPSDRAG\\A\\drag.txt", "drag" );
    make_file( "WPSDRAG\\A\\two.txt", "two" );
    a = _wpclsQueryFolder( _WPObject, "WPSDRAG\\A", FALSE );
    b = _wpclsQueryFolder( _WPObject, "WPSDRAG\\B", FALSE );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSDRAG\\A\\drag.txt" );
    fa = a ? _wpViewObject( (WPObject *)a, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    fb = b ? _wpViewObject( (WPObject *)b, NULLHANDLE, OPEN_CONTENTS, 0 ) : NULLHANDLE;
    ca = WinWindowFromID( fa, FID_CLIENT );
    cb = WinWindowFromID( fb, FID_CLIENT );
    cnra = WinWindowFromID( ca, 1 );
    cnrb = WinWindowFromID( cb, 1 );
    pdi = DrgAllocDraginfo( 1 );
    if( !a || !b || !file || !cnra || !cnrb || !pdi ) {
        check( "drag: folders, a file, views", FALSE );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return;
    }
    memset( &it, 0, sizeof( it ) );
    it.hwndItem = cnra;
    check( "wpFormatDragItem: a file", _wpFormatDragItem( file, &it ) && it.ulItemID && OBJECT_FROM_PREC( (ULONG_PTR)it.ulItemID ) == file
           && ( it.fsSupportedOps & ( DO_MOVEABLE | DO_COPYABLE ) ) == ( DO_MOVEABLE | DO_COPYABLE ) );
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    check( "... as an object and as a file", DrgVerifyRMF( DrgQueryDragitemPtr( pdi, 0 ), "DRM_OBJECT", "DRF_OBJECT" )
           && DrgVerifyRMF( DrgQueryDragitemPtr( pdi, 0 ), "DRM_OS2FILE", NULL ) );
    DrgQueryStrName( it.hstrSourceName, sizeof( name ), name );
    check( "... its name the source name", strcmp( name, "drag.txt" ) == 0 );
    DrgQueryStrName( it.hstrContainerName, sizeof( name ), name );
    check( "... its directory the container name", strlen( name ) > 2 && strcmp( name + strlen( name ) - 2, "A\\" ) == 0 );
    pdi->hwndSource = cnra;
    pdi->usOperation = DO_DEFAULT;
    mr = _wpDragOver( (WPObject *)b, cnrb, pdi );
    check( "wpDragOver: a folder takes it, the default a move",
           SHORT1FROMMR( mr ) == DOR_DROP && SHORT2FROMMR( mr ) == DO_MOVE );
    check( "wpDragOver: a file never takes a drop", SHORT1FROMMR( _wpDragOver( file, cnrb, pdi ) ) == DOR_NEVERDROP );
    pdi->usOperation = 0x0100;
    check( "wpDragOver: an unknown operation", SHORT1FROMMR( _wpDragOver( (WPObject *)b, cnrb, pdi ) ) == DOR_NODROPOP );
    pdi->hwndSource = NULLHANDLE;
    pdi->usOperation = DO_MOVE;
    check( "wpDragOver: from another program, the file taken by its path",
           SHORT1FROMMR( _wpDragOver( (WPObject *)b, cnrb, pdi ) ) == DOR_DROP );
    pdi->hwndSource = cnra;
    check( "wpDrop: moved into the folder", (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE
           && exists( "WPSDRAG\\B\\drag.txt" ) && !exists( "WPSDRAG\\A\\drag.txt" ) && _wpQueryFolder( file ) == b );
    pdi->usOperation = DO_COPY;
    check( "wpDrop: copied back", (LONG)LONGFROMMR( _wpDrop( (WPObject *)a, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE
           && exists( "WPSDRAG\\A\\drag.txt" ) && exists( "WPSDRAG\\B\\drag.txt" ) );
    check( "wpDrop: an object onto itself", (LONG)LONGFROMMR( _wpDrop( file, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ERROR );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );

    /* An item outlives its object: another object made at the same address
     * is not taken for it (round fifty-two). */
    pdi = DrgAllocDraginfo( 1 );
    {
        WPObject *was = _wpclsNew( _WPTransient, "Dragged", "", NULL, FALSE ), *now[16];
        int       k = 0, i;
        BOOL      taken = FALSE, formatted;
        memset( &it, 0, sizeof( it ) );
        it.hwndItem = cnra;
        formatted = pdi && was && _wpFormatDragItem( was, &it );
        if( formatted ) {
            DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
            pdi->hwndSource = cnra;
            pdi->usOperation = DO_LINK;
            taken = SHORT1FROMMR( _wpDragOver( (WPObject *)b, cnrb, pdi ) ) == DOR_DROP;
        }
        check( "drag: an object that is no file is taken", taken );
        if( was ) _wpFree( was );
        do now[k] = _wpclsNew( _WPTransient, "Another", "", NULL, FALSE );
        while( now[k++] != was && k < 16 );
        check( "drag: its item is refused once it went, another object at its address",
               formatted && now[k - 1] == was && SHORT1FROMMR( _wpDragOver( (WPObject *)b, cnrb, pdi ) ) == DOR_NEVERDROP );
        for( i = 0; i < k; i++ ) if( now[i] ) _wpFree( now[i] );
        if( formatted ) DrgDeleteDraginfoStrHandles( pdi );
        if( pdi ) DrgFreeDraginfo( pdi );
    }

    /* Through the views: two.txt from A's view dropped in B's. */
    two = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSDRAG\\A\\two.txt" );
    pdi = DrgAllocDraginfo( 1 );
    if( two && pdi ) {
        CNRDRAGINFO cdi;
        POINTL      at = { 40, 30 }, want;
        PMINIRECORDCORE rec;
        check( "the source view shows it", record_of( cnra, two ) != NULL );
        memset( &it, 0, sizeof( it ) );
        it.hwndItem = cnra;
        _wpFormatDragItem( two, &it );
        DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
        pdi->hwndSource = cnra;
        pdi->usOperation = DO_DEFAULT;
        WinMapWindowPoints( cnrb, HWND_DESKTOP, &at, 1 );
        pdi->xDrop = (SHORT)at.x;
        pdi->yDrop = (SHORT)at.y;
        cdi.pDragInfo = pdi;
        cdi.pRecord = NULL;
        mr = WinSendMsg( cb, WM_CONTROL, MPFROM2SHORT( 1, CN_DRAGOVER ), MPFROMP( &cdi ) );
        check( "CN_DRAGOVER: the view's folder takes it", SHORT1FROMMR( mr ) == DOR_DROP && SHORT2FROMMR( mr ) == DO_MOVE );
        WinSendMsg( cb, WM_CONTROL, MPFROM2SHORT( 1, CN_DROP ), MPFROMP( &cdi ) );
        rec = record_of( cnrb, two );
        want.x = 40;
        want.y = 30;
        check( "CN_DROP: moved, shown where it was dropped", exists( "WPSDRAG\\B\\two.txt" ) && rec
               && rec->ptlIcon.x == want.x && rec->ptlIcon.y == want.y );
        check( "... gone from the view it came from", record_of( cnra, two ) == NULL );
        check( "... the next icon position cleared, the DRAGINFO freed",
               _wpQueryNextIconPos( b ) == NULL && !DrgAccessDraginfo( pdi ) );
        /* A file of another program: only <DRM_OS2FILE>, no object. */
        make_file( "WPSDRAG\\three.txt", "three" );
        pdi = DrgAllocDraginfo( 1 );
        memset( &it, 0, sizeof( it ) );
        DosQueryPathInfo( "WPSDRAG", FIL_QUERYFULLNAME, name, sizeof( name ) );
        strcat( name, "\\" );
        it.hstrType = DrgAddStrHandle( "Plain Text" );
        it.hstrRMF = DrgAddStrHandle( "<DRM_OS2FILE,DRF_UNKNOWN>" );
        it.hstrContainerName = DrgAddStrHandle( name );
        it.hstrSourceName = DrgAddStrHandle( "three.txt" );
        it.fsSupportedOps = DO_MOVEABLE | DO_COPYABLE;
        DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
        pdi->usOperation = DO_COPY;
        check( "a file dropped from another program: copied into the folder",
               (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE
               && exists( "WPSDRAG\\B\\three.txt" ) && exists( "WPSDRAG\\three.txt" ) );
        DrgDeleteDraginfoStrHandles( pdi );
        DrgFreeDraginfo( pdi );
    } else {
        check( "drag: two.txt", FALSE );
    }
    /* A drag from a selected record takes the selection; from another
     * record, that record alone. */
    _wpClose( (WPObject *)b );
    fb = _wpViewObject( (WPObject *)b, NULLHANDLE, OPEN_CONTENTS, 0 );
    cnrb = WinWindowFromID( WinWindowFromID( fb, FID_CLIENT ), 1 );
    {
        PMINIRECORDCORE r1 = (PMINIRECORDCORE)WinSendMsg( cnrb, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
        PMINIRECORDCORE r2 = r1 ? (PMINIRECORDCORE)WinSendMsg( cnrb, CM_QUERYRECORD, MPFROMP( r1 ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) : NULL;
        PMINIRECORDCORE r3 = r2 ? (PMINIRECORDCORE)WinSendMsg( cnrb, CM_QUERYRECORD, MPFROMP( r2 ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) : NULL;
        PDRAGINFO       sel;
        if( r1 && r2 && r3 ) {
            WinSendMsg( cnrb, CM_SETRECORDEMPHASIS, MPFROMP( r1 ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );
            WinSendMsg( cnrb, CM_SETRECORDEMPHASIS, MPFROMP( r2 ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );
            sel = wrp_wps_view_draginfo( cnrb, r2 );
            check( "a drag of a selected record: the selection", sel && DrgQueryDragitemCount( sel ) == 2
                   && OBJECT_FROM_PREC( (ULONG_PTR)DrgQueryDragitemPtr( sel, 0 )->ulItemID ) == *(PVOID *)( r1 + 1 )
                   && OBJECT_FROM_PREC( (ULONG_PTR)DrgQueryDragitemPtr( sel, 1 )->ulItemID ) == *(PVOID *)( r2 + 1 ) );
            if( sel ) { DrgDeleteDraginfoStrHandles( sel ); DrgFreeDraginfo( sel ); }
            sel = wrp_wps_view_draginfo( cnrb, r3 );
            check( "... of another record: that one", sel && DrgQueryDragitemCount( sel ) == 1
                   && OBJECT_FROM_PREC( (ULONG_PTR)DrgQueryDragitemPtr( sel, 0 )->ulItemID ) == *(PVOID *)( r3 + 1 ) );
            if( sel ) { DrgDeleteDraginfoStrHandles( sel ); DrgFreeDraginfo( sel ); }
        } else {
            check( "drag: three records in B's view", FALSE );
        }
    }
    _wpClose( (WPObject *)a );
    _wpClose( (WPObject *)b );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* `viewpage`: a folder with two folders inside, its tree view and its
 * Settings notebook turned to page N (default 1, the tree view's View
 * page), kept up for six
 * seconds (a picture of them for the README, round eight S3). */
static HWND  notebook_of( HWND frame );
static ULONG page_at( HWND nb, ULONG n );
static int viewpage_mode( ULONG at )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    WPFolder *f;
    HWND      tree, settings, nb;
    QMSG      q;
    ULONG     start, now;
    DosCreateDir( "Projects", NULL );
    DosCreateDir( "Projects\\Letters", NULL );
    DosCreateDir( "Projects\\Pictures", NULL );
    DosCreateDir( "Projects\\Pictures\\Holidays", NULL );
    f = _wpclsQueryFolder( _WPObject, "Projects", FALSE );
    if( !f ) return( 1 );
    tree = _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_TREE, 0 );
    settings = _wpViewObject( (WPObject *)f, NULLHANDLE, OPEN_SETTINGS, 0 );
    WinSetWindowPos( tree, HWND_TOP, 20, 330, 250, 220, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    if( settings ) WinSetWindowPos( settings, HWND_TOP, 290, 150, 0, 0, SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );
    nb = settings ? notebook_of( settings ) : NULLHANDLE;
    if( nb ) WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, at ) ), 0 );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &start, sizeof( start ) );
    do {
        while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
        DosSleep( 20 );
        DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof( now ) );
    } while( now - start < 6000 );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}

/* `dragview`: folder A (one file) and folder B in icon views side by
 * side, frames at (40, 200) and (340, 200), 260 x 200; for four seconds the
 * user (the integration test's script) may drag the file from A to B;
 * then whether it moved. */
static int dragview_mode( void )
{
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    WPFolder *a, *b;
    HWND      fa, fb;
    QMSG      q;
    ULONG     start, now;
    DosCreateDir( "WPSDV", NULL );
    DosCreateDir( "WPSDV\\A", NULL );
    DosCreateDir( "WPSDV\\B", NULL );
    make_file( "WPSDV\\A\\moveme.txt", "moved" );
    a = _wpclsQueryFolder( _WPObject, "WPSDV\\A", FALSE );
    b = _wpclsQueryFolder( _WPObject, "WPSDV\\B", FALSE );
    if( !a || !b ) return( 1 );
    fa = _wpViewObject( (WPObject *)a, NULLHANDLE, OPEN_CONTENTS, 0 );
    fb = _wpViewObject( (WPObject *)b, NULLHANDLE, OPEN_CONTENTS, 0 );
    WinSetWindowPos( fa, HWND_TOP, 40, 200, 260, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    WinSetWindowPos( fb, HWND_TOP, 340, 200, 260, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    /* The icons arranged for the new size, once the views have it. */
    while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
    WinSendMsg( WinWindowFromID( WinWindowFromID( fa, FID_CLIENT ), 1 ), CM_ARRANGE, MPFROMLONG( CMA_ARRANGESTANDARD ), 0 );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &start, sizeof( start ) );
    do {
        while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
        DosSleep( 20 );
        DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof( now ) );
    } while( now - start < 4000 );
    printf( "wps_object_test: dragview %s\n",
            exists( "WPSDV\\B\\moveme.txt" ) && !exists( "WPSDV\\A\\moveme.txt" ) ? "moved" : "not moved" );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}

static int save_mode( void )
{
    Card *card = (Card *)_wpclsNew( _Card, "Kept", "OBJECTID=" STORED_ID ";TEXT=from another process", NULL, FALSE );
    check( "save: stored", card && WinQueryObject( STORED_ID ) == _wpQueryHandle( card ) );
    check( "save: one queued by WinCreateObject",
           WinCreateObject( "Card", "Queued", "OBJECTID=" QUEUED_ID ";TEXT=made later", "<WP_DESKTOP>", 0 ) != NULLHANDLE );
    printf( "wps_object_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* "race <tag>": 30 Cards made while another process makes its own (the
 * test runs two at once), each with an object ID of its own; "racecheck"
 * then finds all 60 under 60 handles (ADR-0130 addendum: handles are given
 * out under the user profile's cross-process lock). */
#define RACE_CARDS 30
static int race_mode( const char *tag )
{
    int  i, made = 0;
    char setup[64];
    for( i = 0; i < RACE_CARDS; i++ ) {
        Card *card;
        sprintf( setup, "OBJECTID=<RACE_%s_%d>;TEXT=raced", tag, i );
        card = (Card *)_wpclsNew( _Card, "Raced", setup, NULL, FALSE );
        if( card && _wpQueryHandle( card ) ) made++;
    }
    check( "race: every object stored", made == RACE_CARDS );
    printf( "wps_object_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

static int race_check_mode( void )
{
    HOBJECT seen[2 * RACE_CARDS];
    int     n = 0, i, j, distinct = 1;
    char    id[32];
    const char *tags[2] = { "A", "B" };
    for( j = 0; j < 2; j++ ) {
        for( i = 0; i < RACE_CARDS; i++ ) {
            sprintf( id, "<RACE_%s_%d>", tags[j], i );
            seen[n++] = WinQueryObject( id );
        }
    }
    for( i = 0; i < n; i++ ) {
        if( !seen[i] ) distinct = 0;
        for( j = i + 1; j < n; j++ ) if( seen[i] == seen[j] ) distinct = 0;
    }
    check( "racecheck: both processes' objects, each under a handle of its own", distinct );
    printf( "wps_object_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* "load": the Card another process stored. */
static int load_mode( void )
{
    HOBJECT h;
    Card   *card;
    h = WinQueryObject( STORED_ID );
    check( "load: WinQueryObject finds the stored object", h != NULLHANDLE );
    card = (Card *)_wpclsQueryObject( _WPObject, h );
    check( "load: awakened, its title and text", card && strcmp( _wpQueryTitle( card ), "Kept" ) == 0
           && strcmp( _cardText( card ), "from another process" ) == 0 );
    if( card ) _wpFree( card );
    check( "load: wpFree removed it", WinQueryObject( STORED_ID ) == NULLHANDLE );
    card = (Card *)_wpclsQueryObject( _WPObject, WinQueryObject( QUEUED_ID ) );
    check( "load: WinCreateObject's object made here", card && strcmp( _wpQueryTitle( card ), "Queued" ) == 0
           && strcmp( _cardText( card ), "made later" ) == 0 );
    if( card ) _wpFree( card );
    printf( "wps_object_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

/* Views (ADR-0129 addendum): Note's own view through wpViewObject, a
 * second request switching to it, concurrent views, wpClose; the in-use
 * list and the object's record's in-use emphasis; icons. */
#define OPEN_NOTE ( OPEN_USER + 1 )
extern int note_views_opened, note_views_closed, note_read_aloud;
/* The open folder picker (wppick.c): the frame whose client is of its
 * class, or NULLHANDLE. */
static HWND find_picker( void )
{
    HENUM e = WinBeginEnumWindows( HWND_DESKTOP );
    HWND  w, found = NULLHANDLE;
    char  cls[64];
    while( !found && ( w = WinGetNextWindow( e ) ) != NULLHANDLE ) {
        HWND client = WinWindowFromID( w, FID_CLIENT );
        if( client && WinQueryClassName( client, sizeof( cls ), cls ) && strcmp( cls, "WrpFolderPicker" ) == 0 ) found = w;
    }
    WinEndEnumWindows( e );
    return( found );
}

/* The picker's tree record of folder `name` under its root (C:\), chosen
 * alone; FALSE when it is not there. */
static BOOL pick( HWND picker, const char *name )
{
    HWND            tree = WinWindowFromID( WinWindowFromID( picker, FID_CLIENT ), 10 );
    PMINIRECORDCORE root = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
    PMINIRECORDCORE r;
    if( !root || root == (PMINIRECORDCORE)-1 ) return( FALSE );
    for( r = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, MPFROMP( root ), MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) );
         r && r != (PMINIRECORDCORE)-1;
         r = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        if( stricmp( r->pszIcon, name ) == 0 ) {
            WinSendMsg( tree, CM_SETRECORDEMPHASIS, MPFROMP( root ), MPFROM2SHORT( FALSE, CRA_SELECTED ) );
            WinSendMsg( tree, CM_SETRECORDEMPHASIS, MPFROMP( r ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );
            return( TRUE );
        }
    }
    return( FALSE );
}

/* The picker's answer: its new name, then OK or Cancel. */
static void answer( HWND picker, const char *name, USHORT button )
{
    HWND client = WinWindowFromID( picker, FID_CLIENT );
    if( name ) WinSetWindowText( WinWindowFromID( client, 11 ), (PSZ)name );
    WinSendMsg( client, WM_COMMAND, MPFROMSHORT( button ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, TRUE ) );
}

/* The pop-up menu's Copy, Move and Create shadow: a folder picker each,
 * its tree of the folders under C:\, the action into the folder chosen. */
static void picker_checks( void )
{
    char      full[CCHMAXPATH];
    WPObject *file, *to, *o;
    HWND      picker;
    int       shadows = 0;
    HAB       hab = WinInitialize( 0 );
    HMQ       hmq = WinCreateMsgQueue( hab, 0 );
    DosCreateDir( "C:\\WPSPICK", NULL );
    DosCreateDir( "WPSPSRC", NULL );
    make_file( "WPSPSRC\\p.txt", "pick" );
    DosQueryPathInfo( "WPSPSRC\\p.txt", FIL_QUERYFULLNAME, full, sizeof( full ) );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, full );
    to = (WPObject *)_wpclsQueryFolder( _WPObject, "C:\\WPSPICK", FALSE );
    if( !file || !to ) {
        check( "the picker's files", FALSE );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return;
    }
    /* Copy, under a new name. */
    picker = _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_COPY ) ? find_picker() : NULLHANDLE;
    check( "WPMENUID_COPY: a folder picker", picker != NULLHANDLE );
    check( "... its tree holds C:\\'s folders", picker && pick( picker, "WPSPICK" ) );
    if( picker ) answer( picker, "copied.txt", DID_OK );
    check( "... OK: copied there under the new name, the picker gone",
           exists( "C:\\WPSPICK\\copied.txt" ) && exists( "WPSPSRC\\p.txt" ) && find_picker() == NULLHANDLE );
    /* Cancel: nothing happens. */
    picker = _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_MOVE ) ? find_picker() : NULLHANDLE;
    if( picker ) answer( picker, NULL, DID_CANCEL );
    check( "WPMENUID_MOVE, Cancel: nothing moved, the picker gone",
           picker && exists( "WPSPSRC\\p.txt" ) && find_picker() == NULLHANDLE );
    /* Create shadow, then Move. */
    picker = _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_CREATESHADOW ) ? find_picker() : NULLHANDLE;
    if( picker && pick( picker, "WPSPICK" ) ) answer( picker, NULL, DID_OK );
    for( o = _wpQueryContent( (WPFolder *)to, NULL, QC_FIRST ); o; o = _wpQueryContent( (WPFolder *)to, o, QC_NEXT ) )
        if( _somIsA( o, _WPShadow ) && _wpQueryShadowedObject( (WPShadow *)o, FALSE ) == file ) shadows++;
    check( "WPMENUID_CREATESHADOW: a shadow of it in the folder chosen", picker && shadows == 1 );
    picker = _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_MOVE ) ? find_picker() : NULLHANDLE;
    if( picker && pick( picker, "WPSPICK" ) ) answer( picker, "moved.txt", DID_OK );
    check( "WPMENUID_MOVE, OK: moved there under the new name",
           picker && exists( "C:\\WPSPICK\\moved.txt" ) && !exists( "WPSPSRC\\p.txt" ) && _wpQueryFolder( file ) == (WPFolder *)to );
    /* The shadow and the folder go with the folder. */
    for( o = _wpQueryContent( (WPFolder *)to, NULL, QC_FIRST ); o; o = _wpQueryContent( (WPFolder *)to, NULL, QC_FIRST ) ) {
        if( !_somIsA( o, _WPShadow ) ) break;
        _wpFree( o );
    }
    /* Code review 2026-12-04: wpFree left an open picker and view holding
     * the freed object; now it closes them first. */
    {
        HWND settings;
        picker = _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_COPY ) ? find_picker() : NULLHANDLE;
        settings = _wpViewObject( file, NULLHANDLE, OPEN_SETTINGS, 0 );
        check( "wpFree: its picker and views closed first",
               picker && settings && _wpFree( file ) && find_picker() == NULLHANDLE
               && !WinIsWindow( hab, settings ) && !exists( "C:\\WPSPICK\\moved.txt" ) );
    }
    _wpDelete( to, 0 );
    DosDeleteDir( "WPSPSRC" );
    check( "... and the picker's folder deleted", !exists( "C:\\WPSPICK" ) );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

static void view_checks( void )
{
    HAB         hab = WinInitialize( 0 );
    HMQ         hmq = WinCreateMsgQueue( hab, 0 );
    Note       *note = (Note *)_wpclsNew( _Note, "Groceries", "", NULL, FALSE );
    HWND        cnr, frame, again;
    PMINIRECORDCORE rec;
    RECORDINSERT ri;
    struct { USEITEM u; RECORDITEM r; } in_cnr;
    char        text[80];
    HPOINTER    own;

    /* The object shown in a container: a USAGE_RECORD item. */
    cnr = WinCreateWindow( HWND_DESKTOP, WC_CONTAINER, "", 0, 0, 0, 200, 200, NULLHANDLE, HWND_TOP, 1, NULL, NULL );
    rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_ALLOCRECORD, MPFROMLONG( 0 ), MPFROMSHORT( 1 ) );
    memset( &ri, 0, sizeof( ri ) );
    ri.cb = sizeof( ri );
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.zOrder = CMA_TOP;
    ri.cRecordsInsert = 1;
    WinSendMsg( cnr, CM_INSERTRECORD, MPFROMP( rec ), MPFROMP( &ri ) );
    memset( &in_cnr, 0, sizeof( in_cnr ) );
    in_cnr.u.type = USAGE_RECORD;
    in_cnr.r.hwndCnr = cnr;
    in_cnr.r.pRecord = rec;
    check( "wpAddToObjUseList: a record", _wpAddToObjUseList( note, &in_cnr.u ) );
    check( "wpFindUseItem: it", _wpFindUseItem( note, USAGE_RECORD, NULL ) == &in_cnr.u
           && !_wpFindUseItem( note, USAGE_OPENVIEW, NULL ) );

    check( "wpOpen: WPObject opens no view of its own", _wpOpen( note, NULLHANDLE, OPEN_HELP, 0 ) == NULLHANDLE );
    frame = _wpViewObject( note, NULLHANDLE, OPEN_NOTE, 0 );
    check( "wpViewObject: the class's view opened", frame != NULLHANDLE && note_views_opened == 1 );
    WinQueryWindowText( frame, sizeof( text ), text );
    check( "wpRegisterView: the frame titled", strcmp( text, "Groceries - Text" ) == 0 );
    _wpSetTitle( note, "Fruit" );
    WinQueryWindowText( frame, sizeof( text ), text );
    check( "wpSetTitle: the open view's title follows", strcmp( text, "Fruit - Text" ) == 0 );
    _wpSetTitle( note, "Groceries" );
    check( "USAGE_OPENVIEW: the record in use",
           PVOIDFROMMR( WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_INUSE ) ) ) == (PVOID)rec );
    again = _wpViewObject( note, NULLHANDLE, OPEN_NOTE, 0 );
    check( "wpViewObject again: switched to the open view", again == frame && note_views_opened == 1 );
    check( "wpSwitchTo: a view that is not open", !_wpSwitchTo( note, OPEN_SETTINGS ) );
    check( "wpSetConcurrentView", _wpQueryConcurrentView( note ) == CCVIEW_DEFAULT
           && _wpSetConcurrentView( note, CCVIEW_ON ) && !_wpSetConcurrentView( note, 9 ) );
    again = _wpViewObject( note, NULLHANDLE, OPEN_NOTE, 0 );
    check( "concurrent views on: a second view", again != NULLHANDLE && again != frame && note_views_opened == 2 );
    check( "wpClose: every view closed", _wpClose( note ) && note_views_closed == 2
           && !WinIsWindow( hab, frame ) && !WinIsWindow( hab, again ) && !_wpFindUseItem( note, USAGE_OPENVIEW, NULL ) );
    check( "the last view gone: the record no longer in use",
           PVOIDFROMMR( WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_INUSE ) ) ) == NULL );
    check( "wpDeleteFromObjUseList", _wpDeleteFromObjUseList( note, &in_cnr.u )
           && !_wpDeleteFromObjUseList( note, &in_cnr.u ) );

    /* The pop-up menu: the standard items the style leaves, Note's own
     * from its resource; Close while a view is open; the actions. */
    {
        HWND  menu;
        char  text[40];
        Note *scratch;
        POINTL at = { 10, 10 };
#define HAS( m, id ) ( (BOOL)LONGFROMMR( WinSendMsg( m, MM_ISITEMVALID, MPFROM2SHORT( id, FALSE ), 0 ) ) )
        menu = _wpDisplayMenu( note, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        check( "wpDisplayMenu: Open, Copy, Move, Create shadow and Delete, no Close without a view",
               menu && HAS( menu, WPMENUID_OPEN ) && HAS( menu, WPMENUID_COPY ) && HAS( menu, WPMENUID_MOVE )
               && HAS( menu, WPMENUID_CREATESHADOW ) && HAS( menu, WPMENUID_DELETE ) && !HAS( menu, WPMENUID_CLOSE ) );
        text[0] = '\0';
        WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( 0x6501, sizeof( text ) ), MPFROMP( text ) );
        check( "wpInsertPopupMenuItems: the class's item from its resource, last", strcmp( text, "Read ~aloud" ) == 0
               && SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION, MPFROMSHORT( 7 ), 0 ) ) == 0x6501 );
        text[0] = '\0';
        WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( NOTE_HIGH, sizeof( text ) ), MPFROMP( text ) );
        check( "wpInsertPopupMenuItems: the resource's submenu carried as a cascade",
               HAS( menu, NOTE_VOICE ) && (BOOL)LONGFROMMR( WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( NOTE_HIGH, TRUE ), 0 ) )
               && !HAS( menu, NOTE_HIGH ) && strcmp( text, "~High" ) == 0
               && ( SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMATTR, MPFROM2SHORT( NOTE_HIGH, TRUE ), MPFROMSHORT( MIA_CHECKED ) ) )
                    & MIA_CHECKED ) );
        {
            MENUITEM mi;
            check( "wpDisplayMenu: Help, a conditional cascade of Help index and General help, its default",
                   WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( WPMENUID_HELP, FALSE ), MPFROMP( &mi ) )
                   && ( mi.afStyle & MIS_SUBMENU ) && mi.hwndSubMenu
                   && (BOOL)LONGFROMMR( WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_HELPINDEX, TRUE ), 0 ) )
                   && (ULONG)LONGFROMMR( WinSendMsg( mi.hwndSubMenu, MM_QUERYDEFAULTITEMID, 0, 0 ) ) == WPMENUID_EXTENDEDHELP );
        }
        check( "wpDisplayMenu: Settings after Open, then Help",
               HAS( menu, WPMENUID_PROPERTIES ) && HAS( menu, WPMENUID_HELP )
               && SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION, MPFROMSHORT( 1 ), 0 ) ) == WPMENUID_PROPERTIES
               && SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION, MPFROMSHORT( 2 ), 0 ) ) == WPMENUID_HELP );
        WinDestroyWindow( menu );
        _wpSetStyle( note, _wpQueryStyle( note ) | OBJSTYLE_NOCOPY | OBJSTYLE_NOMOVE );
        menu = _wpDisplayMenu( note, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        check( "wpFilterPopupMenu: no Copy for OBJSTYLE_NOCOPY, no Move for OBJSTYLE_NOMOVE",
               menu && !HAS( menu, WPMENUID_COPY ) && !HAS( menu, WPMENUID_MOVE ) && HAS( menu, WPMENUID_CREATESHADOW ) );
        WinDestroyWindow( menu );
        _wpSetStyle( note, _wpQueryStyle( note ) & ~( OBJSTYLE_NOCOPY | OBJSTYLE_NOMOVE ) );
        _wpSetStyle( note, _wpQueryStyle( note ) | OBJSTYLE_NODELETE );
        frame = _wpViewObject( note, NULLHANDLE, OPEN_NOTE, 0 );
        menu = _wpDisplayMenu( note, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        check( "wpFilterPopupMenu: no Delete for OBJSTYLE_NODELETE; Close with a view open",
               menu && !HAS( menu, WPMENUID_DELETE ) && HAS( menu, WPMENUID_CLOSE ) );
        WinDestroyWindow( menu );
        check( "wpMenuItemSelected: the class's item", _wpMenuItemSelected( note, NULLHANDLE, 0x6501 ) && note_read_aloud == 1 );
        check( "wpMenuItemSelected: Close", _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_CLOSE ) && !WinIsWindow( hab, frame ) );
        _wpSetStyle( note, _wpQueryStyle( note ) & ~OBJSTYLE_NODELETE );
        /* Shown (WinPopupMenu) only with an owner; this test has no GUI to
         * show it on. Other menu types are not made yet. */
        check( "wpDisplayMenu: NULLHANDLE when it cannot be shown, or for another menu",
               _wpDisplayMenu( note, NULLHANDLE, HWND_DESKTOP, &at, MENU_OBJECTPOPUP, 0 ) == NULLHANDLE
               && _wpDisplayMenu( note, NULLHANDLE, NULLHANDLE, NULL, MENU_FOLDERPULLDOWN | MENU_NODISPLAY, 0 ) == NULLHANDLE );
        scratch = (Note *)_wpclsNew( _Note, "Scratch", "", NULL, FALSE );
        check( "wpMenuItemSelected: Delete", scratch && _wpMenuItemSelected( scratch, NULLHANDLE, WPMENUID_DELETE )
               && note_uninits == 3 );
#undef HAS
    }

    /* Folder views: a directory's records in a container, the object
     * behind each, the views' kinds, a title change reaching the record,
     * Enter opening a subfolder, wpClose taking every record out. */
    {
        char            full[CCHMAXPATH];
        WPFolder       *dir;
        WPObject       *obj;
        HWND            icons, tree, details, client, cnr;
        PMINIRECORDCORE rec;
        CNRINFO         ci;
        WPObject       *aobj = NULL;
        NOTIFYRECORDENTER ne;
        DosCreateDir( "WPSVIEW", NULL );
        DosCreateDir( "WPSVIEW\\Sub", NULL );
        DosCreateDir( "WPSVIEW\\Sub\\Deep", NULL );
        DosCreateDir( "WPSVIEW\\Sub\\Deep\\Deeper", NULL );
        make_file( "WPSVIEW\\a.txt", "a" );
        make_file( "WPSVIEW\\b.txt", "b" );
        DosQueryPathInfo( "WPSVIEW", FIL_QUERYFULLNAME, full, sizeof( full ) );
        dir = _wpclsQueryFolder( _WPObject, full, FALSE );
        icons = dir ? _wpViewObject( dir, NULLHANDLE, OPEN_DEFAULT, 0 ) : NULLHANDLE;
        client = WinWindowFromID( icons, FID_CLIENT );
        cnr = WinQueryWindow( client, QW_TOP );
        memset( &ci, 0, sizeof( ci ) );
        WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMSHORT( sizeof( ci ) ) );
        check( "WPFolder: the default view is the icon view of its three entries",
               icons && ( ci.flWindowAttr & CV_ICON ) && ci.cRecords == 3 );
        WinQueryWindowText( icons, sizeof( full ), full );
        check( "... titled with the view", strcmp( full, "WPSVIEW - Icon View" ) == 0 );
        rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
        obj = rec ? (WPObject *)OBJECT_FROM_PREC( rec ) : NULL;
        check( "wpCnrInsertObject: the object behind a record, its core record",
               obj && _wpQueryFolder( obj ) == dir && _wpQueryCoreRecord( obj ) == rec
               && strcmp( rec->pszIcon, _wpQueryTitle( obj ) ) == 0 );
        /* The records sorted by title, case-insensitive. */
        {
            PMINIRECORDCORE a = rec, b;
            BOOL            sorted = a != NULL;
            while( a && ( b = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( a ),
                                                           MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) != NULL
                   && b != (PMINIRECORDCORE)-1 ) {
                if( stricmp( a->pszIcon, b->pszIcon ) > 0 ) sorted = FALSE;
                a = b;
            }
            check( "... its records sorted by title", sorted && strcmp( rec->pszIcon, "a.txt" ) == 0 );
        }
        tree = _wpOpen( dir, NULLHANDLE, OPEN_TREE, 0 );
        memset( &ci, 0, sizeof( ci ) );
        WinSendMsg( WinQueryWindow( WinWindowFromID( tree, FID_CLIENT ), QW_TOP ), CM_QUERYCNRINFO, MPFROMP( &ci ),
                    MPFROMSHORT( sizeof( ci ) ) );
        check( "OPEN_TREE: the folders only, one level ahead of what is shown",
               tree && ( ci.flWindowAttr & CV_TREE ) && ci.cRecords == 2 );
        /* Expanding Sub brings in Deep's own folder (Deeper). */
        {
            HWND            tcnr = WinQueryWindow( WinWindowFromID( tree, FID_CLIENT ), QW_TOP );
            PMINIRECORDCORE sub = (PMINIRECORDCORE)WinSendMsg( tcnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
            PMINIRECORDCORE deep = sub ? (PMINIRECORDCORE)WinSendMsg( tcnr, CM_QUERYRECORD, MPFROMP( sub ),
                                                                      MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ) : NULL;
            PMINIRECORDCORE deeper;
            BOOL            before = deep && deep != (PMINIRECORDCORE)-1
                                     && WinSendMsg( tcnr, CM_QUERYRECORD, MPFROMP( deep ),
                                                    MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ) == NULL;
            if( sub ) WinSendMsg( tcnr, CM_EXPANDTREE, MPFROMP( sub ), 0 );
            deeper = before ? (PMINIRECORDCORE)WinSendMsg( tcnr, CM_QUERYRECORD, MPFROMP( deep ),
                                                           MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ) : NULL;
            check( "CN_EXPANDTREE: the tree fills in as it is expanded",
                   before && deeper && deeper != (PMINIRECORDCORE)-1 && strcmp( deeper->pszIcon, "Deeper" ) == 0 );
        }
        details = _wpOpen( dir, NULLHANDLE, OPEN_DETAILS, 0 );
        memset( &ci, 0, sizeof( ci ) );
        WinSendMsg( WinQueryWindow( WinWindowFromID( details, FID_CLIENT ), QW_TOP ), CM_QUERYCNRINFO, MPFROMP( &ci ),
                    MPFROMSHORT( sizeof( ci ) ) );
        check( "OPEN_DETAILS: the class's details columns (WPObject's and WPFileSystem's)",
               details && ( ci.flWindowAttr & CV_DETAIL ) && ci.cFields == 9 );
        /* A file's record carries its details: its size where the Size
         * column reads it. */
        {
            HWND       dcnr = WinQueryWindow( WinWindowFromID( details, FID_CLIENT ), QW_TOP );
            PFIELDINFO f = (PFIELDINFO)WinSendMsg( dcnr, CM_QUERYDETAILFIELDINFO, 0, MPFROMSHORT( CMA_FIRST ) );
            PMINIRECORDCORE r;
            ULONG      size = 0;
            while( f && f != (PFIELDINFO)-1 && strcmp( (PSZ)f->pTitleData, "Size" ) != 0 )
                f = (PFIELDINFO)WinSendMsg( dcnr, CM_QUERYDETAILFIELDINFO, MPFROMP( f ), MPFROMSHORT( CMA_NEXT ) );
            for( r = (PMINIRECORDCORE)WinSendMsg( dcnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
                 r && r != (PMINIRECORDCORE)-1;
                 r = (PMINIRECORDCORE)WinSendMsg( dcnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
                if( strcmp( _wpQueryTitle( (WPObject *)OBJECT_FROM_PREC( r ) ), "a.txt" ) == 0 && f && f != (PFIELDINFO)-1 )
                    memcpy( &size, (PBYTE)r + f->offStruct, sizeof( size ) );
            }
            check( "... a file's size in its Size column", size == 1 );
        }
        /* Enter on the subfolder's record opens it. */
        for( rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
             rec && !_somIsA( (WPObject *)OBJECT_FROM_PREC( rec ), _WPFolder );
             rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( rec ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) )
            ;
        ne.hwndCnr = cnr;
        ne.fKey = TRUE;
        ne.pRecord = (PRECORDCORE)rec;
        WinSendMsg( client, WM_CONTROL, MPFROM2SHORT( 1, CN_ENTER ), MPFROMP( &ne ) );
        check( "CN_ENTER: the subfolder's own view opened",
               rec && _wpFindUseItem( (WPObject *)OBJECT_FROM_PREC( rec ), USAGE_OPENVIEW, NULL ) != NULL );
        if( rec ) _wpClose( (WPObject *)OBJECT_FROM_PREC( rec ) );
        /* The open view's menu (MENU_OPENVIEWPOPUP): its views, Refresh,
         * Arrange, Sort, Select; the title bar's pull-down is the object's
         * menu. Select all / Deselect all, and Refresh bringing a new file in. */
        {
            HWND            m;
            PMINIRECORDCORE r;
            CNRINFO         info;
            int             sel = 0, recs = 0;
#define HAS_IN( m, id ) ( (BOOL)LONGFROMMR( WinSendMsg( m, MM_ISITEMVALID, MPFROM2SHORT( id, TRUE ), 0 ) ) )
            m = _wpDisplayMenu( dir, NULLHANDLE, NULLHANDLE, NULL, MENU_OPENVIEWPOPUP | MENU_NODISPLAY, 0 );
            check( "MENU_OPENVIEWPOPUP: the views, Refresh, Arrange, Sort, Select all, Close",
                   m && HAS_IN( m, WPMENUID_DETAILS ) && HAS_IN( m, WPMENUID_REFRESH ) && HAS_IN( m, WPMENUID_ARRANGE )
                   && HAS_IN( m, WPMENUID_SORT ) && HAS_IN( m, WPMENUID_SELALL ) && HAS_IN( m, WPMENUID_CLOSE )
                   && !HAS_IN( m, WPMENUID_DELETE ) );
            if( m ) WinDestroyWindow( m );
            check( "... none for an object that is no folder",
                   obj && _wpDisplayMenu( obj, NULLHANDLE, NULLHANDLE, NULL, MENU_OPENVIEWPOPUP | MENU_NODISPLAY, 0 ) == NULLHANDLE );
            m = _wpDisplayMenu( dir, NULLHANDLE, NULLHANDLE, NULL, MENU_TITLEBARPULLDOWN | MENU_NODISPLAY, 0 );
            check( "MENU_TITLEBARPULLDOWN: the object's items", m && HAS_IN( m, WPMENUID_COPY ) && HAS_IN( m, WPMENUID_DELETE ) );
            if( m ) WinDestroyWindow( m );
            _wpMenuItemSelected( dir, icons, WPMENUID_SELALL );
            for( r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
                 r && r != (PMINIRECORDCORE)-1;
                 r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
                recs++;
                if( r->flRecordAttr & CRA_SELECTED ) sel++;
            }
            check( "WPMENUID_SELALL: every record selected", recs > 0 && sel == recs );
            _wpMenuItemSelected( dir, icons, WPMENUID_DESELALL );
            check( "WPMENUID_DESELALL: none",
                   WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_SELECTED ) ) == 0 );
            make_file( "WPSVIEW\\c.txt", "c" );
            check( "WPMENUID_REFRESH", _wpMenuItemSelected( dir, icons, WPMENUID_REFRESH ) );
            memset( &info, 0, sizeof( info ) );
            WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &info ), MPFROMSHORT( sizeof( info ) ) );
            check( "... the new file in the icon view", (int)info.cRecords == recs + 1 );
        }
        /* a.txt (the first record) moved, as by the user. */
        rec = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
        aobj = rec ? (WPObject *)OBJECT_FROM_PREC( rec ) : NULL;
        if( rec ) {
            rec->ptlIcon.x = 300;
            rec->ptlIcon.y = 150;
            WinSendMsg( cnr, CM_INVALIDATERECORD, MPFROMP( &rec ), MPFROM2SHORT( 1, CMA_NOREPOSITION ) );
        }
        check( "wpClose: the views gone, no record left", _wpClose( dir ) && !WinIsWindow( hab, icons )
               && !WinIsWindow( hab, tree ) && !WinIsWindow( hab, details ) && obj && _wpQueryCoreRecord( obj ) == NULL );
        /* Icon positions: stored in the folder's .ICONPOS when the icon
         * view closes, used when it opens again; ICONPOS= in percent. */
        if( dir && aobj ) {
            char            id[CCHMAXSTRING], want[CCHMAXSTRING];
            POINTL          at = { 0, 0 }, nx = { 7, 9 };
            PPOINTL         pn;
            HWND            again, acnr;
            PMINIRECORDCORE r;
            WPObject       *bobj, *o;
            RECTL           rc;
            snprintf( want, sizeof( want ), "%sa.txt", _somGetClassName( aobj ) );
            check( "wpIdentify: the class name, then the file name", _wpIdentify( aobj, id ) && strcmp( id, want ) == 0 );
            check( "wpClose: the icon view's positions stored (.ICONPOS)",
                   _wpQueryIconPosition( (WPFolder *)dir, id, &at, NULL ) && at.x == 300 && at.y == 150 );
            _wpFreeIconPosData( (WPFolder *)dir );
            again = _wpViewObject( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
            acnr = WinQueryWindow( WinWindowFromID( again, FID_CLIENT ), QW_TOP );
            for( r = (PMINIRECORDCORE)WinSendMsg( acnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
                 r && r != (PMINIRECORDCORE)-1 && (WPObject *)OBJECT_FROM_PREC( r ) != aobj;
                 r = (PMINIRECORDCORE)WinSendMsg( acnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {}
            /* Where the container has it, not what was written there. */
            if( r && r != (PMINIRECORDCORE)-1 ) WinSendMsg( acnr, CM_QUERYRECORDINFO, MPFROMP( &r ), MPFROMSHORT( 1 ) );
            check( "... the icon back there when the view opens again",
                   r && r != (PMINIRECORDCORE)-1 && r->ptlIcon.x == 300 && r->ptlIcon.y == 150 );
            _wpClose( dir );
            check( "wpStoreIconPosData: nothing stored, no position",
                   _wpStoreIconPosData( (WPFolder *)dir, NULL, 0 ) && !_wpQueryIconPosition( (WPFolder *)dir, id, &at, NULL ) );
            for( bobj = NULL, o = _wpQueryContent( (WPFolder *)dir, NULL, QC_FIRST ); o; o = _wpQueryContent( (WPFolder *)dir, o, QC_NEXT ) )
                if( strcmp( _wpQueryTitle( o ), "b.txt" ) == 0 ) bobj = o;
            if( bobj ) _wpSetup( bobj, "ICONPOS=50,25" );
            again = _wpViewObject( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
            acnr = WinQueryWindow( WinWindowFromID( again, FID_CLIENT ), QW_TOP );
            WinQueryWindowRect( acnr, &rc );
            for( r = (PMINIRECORDCORE)WinSendMsg( acnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
                 r && r != (PMINIRECORDCORE)-1 && (WPObject *)OBJECT_FROM_PREC( r ) != bobj;
                 r = (PMINIRECORDCORE)WinSendMsg( acnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {}
            if( r && r != (PMINIRECORDCORE)-1 ) WinSendMsg( acnr, CM_QUERYRECORDINFO, MPFROMP( &r ), MPFROMSHORT( 1 ) );
            check( "ICONPOS=50,25: the icon at that part of the view, without a saved position",
                   bobj && r && r != (PMINIRECORDCORE)-1 && r->ptlIcon.x == rc.xRight / 2 && r->ptlIcon.y == rc.yTop / 4 );
            _wpClose( dir );
            _wpSetNextIconPos( (WPFolder *)dir, &nx );
            pn = _wpQueryNextIconPos( (WPFolder *)dir );
            check( "wpSetNextIconPos / wpQueryNextIconPos", pn && pn->x == 7 && pn->y == 9
                   && _wpSetNextIconPos( (WPFolder *)dir, NULL ) && _wpQueryNextIconPos( (WPFolder *)dir ) == NULL );
        }
        if( dir ) _wpDelete( dir, 0 );
        check( "... and the tree deleted", !exists( "WPSVIEW" ) );
    }

    /* WPProgram: setup keys, details, stored and awakened; running this
     * program (WinStartApp), a second copy, wpClose ending both, and the
     * end of a run noticed (WM_APPTERMINATENOTIFY). */
    {
        PTIB         tib;
        PPIB         pib;
        char         self[CCHMAXPATH], buf[1024];
        WPObject    *prog;
        PPROGDETAILS pd = (PPROGDETAILS)buf;
        ULONG        cb = 0;
        HOBJECT      h;
        HAPP         a, b;
        PROGDETAILS  set;
        QMSG         q;
        int          i;
        DosGetInfoBlocks( &tib, &pib );
        DosQueryModuleName( pib->pib_hmte, sizeof( self ), self );
        snprintf( buf, sizeof( buf ), "EXENAME=%s;PARAMETERS=noop;PROGTYPE=WINDOWABLEVIO;SET=A=1;SET=B=2;SET=A=3", self );
        prog = _wpclsNew( _WPProgram, "Runner", buf, NULL, FALSE );
        check( "WPProgram: made, its default view OPEN_RUNNING",
               prog && _wpQueryDefaultView( prog ) == OPEN_RUNNING && strcmp( _wpQueryTitle( prog ), "Runner" ) == 0 );
        if( !prog ) goto program_done;
        /* A program object shows its program file's own icon, and so does
         * the file in its folder; a program not there keeps the class's.
         * C:\APPICON.EXE is a copy of this program on drive C (the test
         * puts it there: this program itself may run from outside the
         * drives). */
        {
            WPObject *file = (WPObject *)_wpclsQueryObjectFromPath( _WPFileSystem, "C:\\APPICON.EXE" );
            WPObject *app = _wpclsNew( _WPProgram, "Its icon", "EXENAME=C:\\APPICON.EXE", NULL, FALSE );
            WPObject *none = _wpclsNew( _WPProgram, "Missing", "EXENAME=C:\\NOWHERE\\NONE.EXE", NULL, FALSE );
            HPOINTER  own = app ? _wpQueryIcon( app ) : NULLHANDLE;
            check( "WPProgram: its program's own icon", own && own != _wpclsQueryIcon( (M_WPObject *)_WPProgram ) );
            check( "WPDataFile: a program file shows its own icon", file && _wpQueryIcon( file ) == own );
            check( "WPProgram: a missing program shows the class's icon",
                   none && _wpQueryIcon( none ) == _wpclsQueryIcon( (M_WPObject *)_WPProgram ) );
            if( file ) _wpUnlockObject( file );
            if( app ) _wpFree( app );
            if( none ) _wpFree( none );
        }
        check( "wpQueryProgDetails: the size alone",
               _wpQueryProgDetails( (WPProgram *)prog, NULL, &cb ) && cb > sizeof( PROGDETAILS ) && cb <= sizeof( buf ) );
        cb = sizeof( buf );
        check( "wpQueryProgDetails: the setup keys' details", _wpQueryProgDetails( (WPProgram *)prog, pd, &cb )
               && strcmp( pd->pszExecutable, self ) == 0 && strcmp( pd->pszParameters, "noop" ) == 0
               && pd->progt.progc == PROG_WINDOWABLEVIO && memcmp( pd->pszEnvironment, "B=2\0A=3\0\0", 9 ) == 0 );
        memset( &set, 0, sizeof( set ) );
        set.Length = sizeof( set );
        set.progt.progc = PROG_WINDOWABLEVIO;
        set.pszExecutable = self;
        set.pszParameters = "wait";
        check( "wpSetProgDetails", _wpSetProgDetails( (WPProgram *)prog, &set ) );
        /* Round six's final review: a structure too short for swpInitial
         * keeps the start state. */
        set.swpInitial.fl = SWP_MAXIMIZE;
        _wpSetProgDetails( (WPProgram *)prog, &set );
        set.Length = offsetof( PROGDETAILS, swpInitial );
        set.swpInitial.fl = 0;
        cb = sizeof( buf );
        check( "wpSetProgDetails: a short structure keeps the start state",
               _wpSetProgDetails( (WPProgram *)prog, &set ) && _wpQueryProgDetails( (WPProgram *)prog, pd, &cb )
               && ( pd->swpInitial.fl & SWP_MAXIMIZE ) && strcmp( pd->pszParameters, "wait" ) == 0 );
        set.Length = sizeof( set );
        _wpSetProgDetails( (WPProgram *)prog, &set );
        h = _wpQueryHandle( prog );
        _somFree( prog );
        prog = _wpclsQueryObject( _WPObject, h );
        cb = sizeof( buf );
        check( "WPProgram: stored and awakened with its details", prog && _somIsA( prog, _WPProgram )
               && _wpQueryProgDetails( (WPProgram *)prog, pd, &cb ) && strcmp( pd->pszParameters, "wait" ) == 0 );
        if( !prog ) goto program_done;
        _wpUnlockObject( prog );
        a = (HAPP)_wpViewObject( prog, NULLHANDLE, OPEN_DEFAULT, 0 );
        check( "wpViewObject: the program started, a running view", a != NULLHANDLE
               && _wpFindUseItem( prog, USAGE_OPENVIEW, NULL ) != NULL );
        b = (HAPP)_wpViewObject( prog, NULLHANDLE, OPEN_DEFAULT, 0 );
        check( "... opened again: another copy", b != NULLHANDLE && b != a );
        check( "wpClose: both ended", _wpClose( prog ) && !_wpFindUseItem( prog, USAGE_OPENVIEW, NULL ) );
        set.pszParameters = "noop";
        _wpSetProgDetails( (WPProgram *)prog, &set );
        a = (HAPP)_wpViewObject( prog, NULLHANDLE, OPEN_RUNNING, 0 );
        for( i = 0; i < 100 && _wpFindUseItem( prog, USAGE_OPENVIEW, NULL ); i++ ) {
            while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
            DosSleep( 100 );
        }
        check( "WM_APPTERMINATENOTIFY: a run that ended is no longer open",
               a != NULLHANDLE && !_wpFindUseItem( prog, USAGE_OPENVIEW, NULL ) );
        drop_on_program( hab, prog, &set );
        open_with_association( hab, prog );
        menu_page_checks( hab, prog );
        launchpad_program_drop( hab, prog );
        _wpFree( prog );
    program_done:;
    }

    /* Shadows and the desktop: a shadow of a stored object (titles, icon,
     * stored and awakened, SHADOWID, a shadow of a shadow), the refusals,
     * <WP_DESKTOP> made on first request, a folder's shadow on the desktop
     * opening the folder, Delete taking the shadow only. */
    {
        WPObject *card, *sh, *sh2, *sh3, *desk, *fold, *fsh;
        HOBJECT   h;
        HWND      view;
        char      full[CCHMAXPATH];
        WPShadowNewClass( WPShadow_MajorVersion, WPShadow_MinorVersion );
        card = _wpclsNew( _Card, "Linked", "TEXT=x;OBJECTID=<WP_CARDLINK>", NULL, FALSE );
        sh = card ? _wpCreateShadowObject( card, NULL, FALSE ) : NULL;
        check( "wpCreateShadowObject: a WPShadow linked to the object", sh && _somIsA( sh, _WPShadow )
               && _wpQueryShadowedObject( (WPShadow *)sh, FALSE ) == card && strcmp( _wpQueryTitle( sh ), "Linked" ) == 0 );
        if( !sh ) goto shadow_done;
        check( "wpSetTitle renames the object, wpSetShadowTitle the shadow only",
               _wpSetTitle( sh, "Renamed" ) && strcmp( _wpQueryTitle( card ), "Renamed" ) == 0
               && _wpSetShadowTitle( (WPShadow *)sh, "Mine" ) && strcmp( _wpQueryTitle( sh ), "Mine" ) == 0
               && strcmp( _wpQueryTitle( card ), "Renamed" ) == 0 );
        _wpSetIcon( card, WinQuerySysPointer( HWND_DESKTOP, SPTR_FOLDER, FALSE ) );
        check( "wpQueryIcon: the object's", _wpQueryIcon( sh ) == _wpQueryIcon( card ) );
        sh2 = _wpCreateShadowObject( sh, NULL, FALSE );
        check( "a shadow of a shadow links to the original", sh2 && _wpQueryShadowedObject( (WPShadow *)sh2, FALSE ) == card );
        if( sh2 ) _wpFree( sh2 );
        h = _wpQueryHandle( sh );
        _somFree( sh );
        sh = _wpclsQueryObject( _WPObject, h );
        check( "WPShadow: stored and awakened, still linked", sh && _somIsA( sh, _WPShadow )
               && _wpQueryShadowedObject( (WPShadow *)sh, FALSE ) == card && strcmp( _wpQueryTitle( sh ), "Mine" ) == 0 );
        if( sh ) _wpUnlockObject( sh );
        sh3 = _wpclsNew( _WPShadow, "", "SHADOWID=<WP_CARDLINK>", NULL, FALSE );
        check( "SHADOWID: linked by the object's ID, titled with its title",
               sh3 && _wpQueryShadowedObject( (WPShadow *)sh3, FALSE ) == card && strcmp( _wpQueryTitle( sh3 ), "Renamed" ) == 0 );
        if( sh3 ) _wpFree( sh3 );
        {
            /* A shadow whose object is gone is no object to link to: a
             * shadow of a shadow, or a circle of them, never comes to be. */
            WPObject *gone = _wpclsNew( _somGetClass( card ), "Gone", "OBJECTID=<WP_GONECARD>", NULL, FALSE );
            WPObject *first = gone ? _wpCreateShadowObject( gone, NULL, FALSE ) : NULL;
            WPObject *second = _wpCreateShadowObject( card, NULL, FALSE );
            if( gone ) _wpFree( gone );
            check( "a shadow without its object is linked to by none",
                   first && second && !_wpQueryShadowedObject( (WPShadow *)first, FALSE )
                   && !_wpSetLinkToObject( (WPShadow *)second, first ) && !_wpSetLinkToObject( (WPShadow *)first, second ) == 0
                   && _wpQueryShadowedObject( (WPShadow *)first, FALSE ) == card
                   && _wpQueryShadowedObject( (WPShadow *)second, FALSE ) == card );
            if( first ) _wpFree( first );
            if( second ) _wpFree( second );
        }
        check( "wpCreateShadowObject: NULL for an object without a handle", _wpCreateShadowObject( note, NULL, FALSE ) == NULL );
        _wpSetStyle( card, _wpQueryStyle( card ) | OBJSTYLE_NOLINK );
        check( "... and for OBJSTYLE_NOLINK", _wpCreateShadowObject( card, NULL, FALSE ) == NULL );
        check( "the menu's Delete deletes the shadow, not the object",
               sh && _wpMenuItemSelected( sh, NULLHANDLE, WPMENUID_DELETE ) && WinQueryObject( "<WP_CARDLINK>" ) != NULLHANDLE );

        desk = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
        check( "<WP_DESKTOP>: the desktop, made on first request", desk && _somIsA( desk, _WPDesktop )
               && _wpIsCurrentDesktop( (WPDesktop *)desk ) && exists( "C:\\Desktop" )
               && WinQueryObject( "<WP_DESKTOP>" ) == _wpQueryHandle( desk ) );
        check( "... the same object when asked again", desk && (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE ) == desk );
        DosCreateDir( "WPSSHADOW", NULL );
        DosQueryPathInfo( "WPSSHADOW", FIL_QUERYFULLNAME, full, sizeof( full ) );
        fold = (WPObject *)_wpclsQueryFolder( _WPObject, full, FALSE );
        fsh = ( desk && fold ) ? _wpCreateShadowObject( fold, (WPFolder *)desk, FALSE ) : NULL;
        check( "a folder's shadow on the desktop", fsh && _wpQueryContent( (WPFolder *)desk, NULL, QC_FIRST ) == fsh );
        view = fsh ? _wpViewObject( fsh, NULLHANDLE, OPEN_DEFAULT, 0 ) : NULLHANDLE;
        check( "... opening the folder's view", view != NULLHANDLE && _wpFindUseItem( fold, USAGE_OPENVIEW, NULL ) != NULL );
        /* The other system folders: made on first request, their parents
         * first, under the desktop (Warpine's own places). */
        {
            WPObject *start = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_START>", FALSE );
            WPObject *sys = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_OS2SYS>", FALSE );
            WPObject *nowhere = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_NOWHERE>", FALSE );
            check( "<WP_START>: the Startup folder, made with the System folder it is in",
                   start && sys && _wpQueryFolder( start ) == sys && _wpQueryFolder( sys ) == desk
                   && exists( "C:\\Desktop\\System\\Startup" )
                   && WinQueryObject( "<WP_START>" ) == _wpQueryHandle( start ) );
            check( "<WP_NOWHERE>, <LOCATION_DESKTOP>: the hidden folder, the active desktop",
                   nowhere && exists( "C:\\Nowhere" ) && desk
                   && WinQueryObject( "<LOCATION_DESKTOP>" ) == _wpQueryHandle( desk )
                   && _wpclsQueryFolder( _WPObject, "<WP_NOSUCH>", FALSE ) == NULL );
            if( nowhere ) _wpDelete( nowhere, 0 );
            if( sys ) _wpDelete( sys, 0 );
        }
        if( fold ) _wpClose( fold );
        if( fsh ) _wpFree( fsh );
        if( fold ) _wpDelete( fold, 0 );
        if( desk ) _wpDelete( desk, 0 );
        _wpSetStyle( card, _wpQueryStyle( card ) & ~OBJSTYLE_NOLINK );
        _wpFree( card );
    shadow_done:;
    }

    /* Icons: the class's, then the object's own. */
    check( "wpQueryIcon: the class's icon",
           _wpQueryIcon( note ) == WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE ) && _wpQueryIcon( note ) != NULLHANDLE );
    own = WinQuerySysPointer( HWND_DESKTOP, SPTR_FOLDER, FALSE );
    check( "wpSetIcon / wpQueryIcon", _wpSetIcon( note, own ) && _wpQueryIcon( note ) == own );

    _wpFree( note );
    WinDestroyWindow( cnr );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* The top-level window titled `title`, or NULLHANDLE. */
static HWND find_top( HAB hab, const char *title )
{
    HENUM henum = WinBeginEnumWindows( HWND_DESKTOP );
    HWND  w, found = NULLHANDLE;
    char  text[80];
    while( !found && ( w = WinGetNextWindow( henum ) ) != NULLHANDLE ) {
        WinQueryWindowText( w, sizeof( text ), text );
        if( WinIsWindowVisible( w ) && strcmp( text, title ) == 0 ) found = w;
    }
    WinEndEnumWindows( henum );
    (void)hab;
    return( found );
}

/* Help (ADR-0143): the classes' panels in Warpine's WPHELP.HLP, an object's
 * own (wpSetDefaultHelp, HELPPANEL= / HELPLIBRARY=, kept with its state),
 * wpDisplayHelp and the menu's Help item showing a panel, and the Help
 * Manager's HM_DISPLAY_HELP on the program's own instance. */
static void help_checks( void )
{
    HAB      hab = WinInitialize( 0 );
    HMQ      hmq = WinCreateMsgQueue( hab, 0 );
    char     lib[CCHMAXPATH], text[200];
    ULONG    panel;
    Note    *note;
    HELPINIT hi;
    HWND     help, win;
    check( "wpclsQueryDefaultHelp: WPObject's panel in WPHELP.HLP",
           _wpclsQueryDefaultHelp( _WPObject, &panel, lib ) && panel == 100 && strcmp( lib, "WPHELP.HLP" ) == 0 );
    check( "wpclsQueryDefaultHelp: the data file, folder, desktop and program panels",
           _wpclsQueryDefaultHelp( _WPDataFile, &panel, lib ) && panel == 110
           && _wpclsQueryDefaultHelp( _WPFolder, &panel, lib ) && panel == 120
           && _wpclsQueryDefaultHelp( _WPDesktop, &panel, lib ) && panel == 130
           && _wpclsQueryDefaultHelp( _WPProgram, &panel, lib ) && panel == 140 );
    note = (Note *)_wpclsNew( _Note, "Helpful", "HELPPANEL=120;HELPLIBRARY=MY.HLP", NULL, FALSE );
    if( !note ) { check( "help: a Note", FALSE ); WinDestroyMsgQueue( hmq ); WinTerminate( hab ); return; }
    check( "wpSetup: HELPPANEL and HELPLIBRARY",
           _wpQueryDefaultHelp( note, &panel, lib ) && panel == 120 && strcmp( lib, "MY.HLP" ) == 0 );
    check( "wpSetDefaultHelp: NULL keeps the class's library",
           _wpSetDefaultHelp( note, 130, NULL ) && _wpQueryDefaultHelp( note, &panel, lib )
           && panel == 130 && strcmp( lib, "WPHELP.HLP" ) == 0 );
    _wpSetDefaultHelp( note, 0, NULL );
    check( "wpQueryDefaultHelp: the class's panel again", _wpQueryDefaultHelp( note, &panel, lib ) && panel == 100 );
    check( "wpDisplayHelp: a panel of WPHELP.HLP", _wpDisplayHelp( note, 140, "WPHELP.HLP" ) );
    win = find_top( hab, "Help - Programs" );
    text[0] = '\0';
    if( win ) WinQueryWindowText( WinWindowFromID( win, 1 ), sizeof( text ), text );
    check( "wpDisplayHelp: the panel's title and text in a help window",
           win && strncmp( text, "A program object starts a program.", 34 ) == 0 );
    check( "wpDisplayHelp: no such panel, no such library",
           !_wpDisplayHelp( note, 999, "WPHELP.HLP" ) && !_wpDisplayHelp( note, 100, "NONE.HLP" ) );
    check( "wpMenuItemSelected: Help shows the default panel",
           _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_HELP ) && find_top( hab, "Help - Objects" ) );
    check( "wpMenuItemSelected: Help index shows the library's index",
           _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_HELPINDEX ) && find_top( hab, "Help - Index" ) );
    check( "wpMenuItemSelected: General help, the default panel again",
           _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_EXTENDEDHELP ) && find_top( hab, "Help - Objects" ) );
    /* Round five: Using help and Keys help, the shell's own panels. */
    check( "wpMenuItemSelected: Using help shows its panel",
           _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_HELP_FOR_HELP ) && find_top( hab, "Help - Using help" ) );
    check( "wpMenuItemSelected: Keys help shows its panel",
           _wpMenuItemSelected( note, NULLHANDLE, WPMENUID_HELPKEYS ) && find_top( hab, "Help - Keys help" ) );
    {
        HWND menu = _wpDisplayMenu( (WPObject *)note, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        check( "the Help cascade: Using help and Keys help",
               menu && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_HELP_FOR_HELP, TRUE ), 0 )
               && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_HELPKEYS, TRUE ), 0 ) );
        if( menu ) WinDestroyWindow( menu );
    }
    check( "wpMenuItemHelpSelected: FALSE in WPObject", !_wpMenuItemHelpSelected( note, WPMENUID_OPEN ) );
    _wpFree( note );

    /* The program's own help instance. */
    memset( &hi, 0, sizeof( hi ) );
    hi.cb = sizeof( hi );
    hi.pszHelpWindowTitle = (PSZ)"Test help";
    hi.pszHelpLibraryName = (PSZ)"NONE.HLP WPHELP.HLP";
    help = WinCreateHelpInstance( hab, &hi );
    check( "HM_DISPLAY_HELP: by number, from the second library",
           help && (ULONG)LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( 110 ), MPFROMSHORT( HM_RESOURCEID ) ) ) == 0
           && find_top( hab, "Test help - Data files" ) );
    check( "HM_DISPLAY_HELP: by name",
           (ULONG)LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMP( "WPFolder" ), MPFROMSHORT( HM_PANELNAME ) ) ) == 0
           && find_top( hab, "Test help - Folders" ) );
    check( "HM_DISPLAY_HELP: HMERR_PANEL_NOT_FOUND",
           (ULONG)LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( 999 ), MPFROMSHORT( HM_RESOURCEID ) ) ) == HMERR_PANEL_NOT_FOUND );
    check( "HM_DISMISS_WINDOW: the help window hidden",
           WinSendMsg( help, HM_DISMISS_WINDOW, 0, 0 ) == 0 && !find_top( hab, "Test help - Folders" ) );
    WinDestroyHelpInstance( help );
    hi.pszHelpLibraryName = (PSZ)"NONE.HLP";
    help = WinCreateHelpInstance( hab, &hi );
    check( "HM_DISPLAY_HELP: HMERR_OPEN_LIB_FILE",
           (ULONG)LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( 100 ), MPFROMSHORT( HM_RESOURCEID ) ) ) == HMERR_OPEN_LIB_FILE );
    WinDestroyHelpInstance( help );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* ---- Settings notebooks (ADR-0144) ---- */

static void pump( HAB hab )
{
    QMSG q;
    while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
}

/* The notebook of a Settings view, its n-th page (from 0), a page's tab
 * text and window. */
static HWND notebook_of( HWND frame )
{
    return( WinWindowFromID( WinWindowFromID( frame, FID_CLIENT ), 1 ) );
}

static ULONG page_at( HWND nb, ULONG n )
{
    ULONG id = (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGEID, 0, MPFROM2SHORT( BKA_FIRST, 0 ) ) );
    while( n-- && id ) id = (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGEID, MPFROMLONG( id ), MPFROM2SHORT( BKA_NEXT, 0 ) ) );
    return( id );
}

static BOOL tab_is( HWND nb, ULONG n, const char *text )
{
    char     buf[40];
    BOOKTEXT bt;
    bt.pString = buf;
    bt.textLen = sizeof( buf );
    buf[0] = '\0';
    WinSendMsg( nb, BKM_QUERYTABTEXT, MPFROMLONG( page_at( nb, n ) ), MPFROMP( &bt ) );
    return( strcmp( buf, text ) == 0 );
}

static HWND page_window( HWND nb, ULONG n )
{
    return( (HWND)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG( page_at( nb, n ) ), 0 ) ) );
}

static ULONG pages( HWND nb )
{
    return( (ULONG)LONGFROMMR( WinSendMsg( nb, BKM_QUERYPAGECOUNT, 0, 0 ) ) );
}

static BOOL checked( HWND page, ULONG id )
{
    return( (BOOL)LONGFROMMR( WinSendDlgItemMsg( page, id, BM_QUERYCHECK, 0, 0 ) ) );
}

/* A notebook button clicked (its command goes to the top page). */
static void press( HAB hab, HWND nb, ULONG id )
{
    WinSendMsg( WinWindowFromID( nb, id ), BM_CLICK, MPFROMSHORT( TRUE ), 0 );
    pump( hab );
}

/* Text put in a page's entry field, and its EN_CHANGE (which the entry
 * field sends for typing). */
static void type_text( HAB hab, HWND page, ULONG id, const char *text )
{
    WinSetDlgItemText( page, id, (PSZ)text );
    WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( id, EN_CHANGE ), MPFROMHWND( WinWindowFromID( page, id ) ) );
    pump( hab );
}

static void command( HAB hab, HWND page, ULONG id )
{
    WinSendMsg( page, WM_COMMAND, MPFROMSHORT( id ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
    pump( hab );
}

/* An object a package made through the Workplace Shell (ADR-0170: the
 * Shell records its package in WrpWPS:Owners) names it on its General
 * page. */
static void owned_card_checks( HAB hab )
{
    WPObject *card = _wpclsNew( _Card, "Owned card", "OBJECTID=<WRP_OWNED_CARD>", NULL, FALSE );
    HWND      frame, nb, gen;
    char      line[64] = "";
    if( !card ) { check( "settings: an owned Card", FALSE ); return; }
    PrfWriteProfileString( HINI_USERPROFILE, "WrpWPS:Owners", "<WRP_OWNED_CARD>", "org.example.pkg" );
    frame = _wpViewObject( card, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    if( nb ) WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 1 ) ), 0 );
    gen = nb ? page_window( nb, 1 ) : NULLHANDLE;
    if( gen ) WinQueryDlgItemText( gen, 102, sizeof( line ), line );
    check( "General page: a package's object names its package", strcmp( line, "Made by package org.example.pkg" ) == 0 );
    _wpClose( card );
    pump( hab );
    PrfWriteProfileString( HINI_USERPROFILE, "WrpWPS:Owners", "<WRP_OWNED_CARD>", NULL );
    _wpFree( card );
}

/* The Window and General pages of a Card (WPAbstract, kept in the user
 * profile); the setup keys, the view's hide button and minimizing. */
static void window_page_checks( HAB hab )
{
    WPObject *card = _wpclsNew( _Card, "Settings card", "HIDEBUTTON=YES;MINWIN=HIDE;CCVIEW=YES", NULL, FALSE );
    HWND      frame, nb, win, gen, minmax;
    HOBJECT   h;
    if( !card ) { check( "settings: a Card", FALSE ); return; }
    check( "wpSetup: HIDEBUTTON, MINWIN and CCVIEW",
           _wpQueryButtonAppearance( card ) == HIDEBUTTON && _wpQueryMinWindow( card ) == MINWIN_HIDDEN
           && _wpQueryConcurrentView( card ) == CCVIEW_ON );
    check( "wpclsQueryButtonAppearance: the system's minimize button", _wpclsQueryButtonAppearance( _WPObject ) == MINBUTTON );
    frame = _wpViewObject( card, NULLHANDLE, OPEN_SETTINGS, 0 );
    check( "OPEN_SETTINGS: the Settings view, titled", frame && find_top( hab, "Settings card - Settings" ) == frame );
    if( !frame ) { _wpFree( card ); return; }
    minmax = WinWindowFromID( frame, FID_MINMAX );
    check( "Settings view: a hide button (HIDEBUTTON=YES)",
           minmax && (BOOL)LONGFROMMR( WinSendMsg( minmax, MM_ISITEMVALID, MPFROM2SHORT( SC_HIDE, FALSE ), 0 ) )
           && !(BOOL)LONGFROMMR( WinSendMsg( minmax, MM_ISITEMVALID, MPFROM2SHORT( SC_MINIMIZE, FALSE ), 0 ) ) );
    nb = notebook_of( frame );
    check( "Settings view: a tabbed notebook, Window above General",
           nb && ( WinQueryWindowULong( nb, QWL_STYLE ) & BKS_TABBEDDIALOG ) && pages( nb ) == 2
           && tab_is( nb, 0, "Window" ) && tab_is( nb, 1, "General" ) );
    check( "Settings view: Undo, Default and Help notebook buttons",
           WinWindowFromID( nb, WPSETTINGS_UNDO ) && WinWindowFromID( nb, WPSETTINGS_DEFAULT )
           && WinWindowFromID( nb, WPSETTINGS_HELP ) );
    win = page_window( nb, 0 );
    /* The page's IDs: Warpine's (wpsettings.c). */
    check( "Window page: the object's settings checked",
           win && checked( win, 200 ) && !checked( win, 201 ) && checked( win, 202 ) && checked( win, 206 ) );
    WinSendDlgItemMsg( win, 201, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
    pump( hab );
    check( "Window page: Minimize button chosen", _wpQueryButtonAppearance( card ) == MINBUTTON && checked( win, 201 ) );
    WinSendMsg( frame, WM_SYSCOMMAND, MPFROMSHORT( SC_MINIMIZE ), MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    pump( hab );
    check( "MINWIN_HIDDEN: the minimized view hides", !WinIsWindowVisible( frame ) );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, 0, 0, SWP_SHOW | SWP_RESTORE );
    press( hab, nb, WPSETTINGS_UNDO );
    check( "Undo: the Window page's values back", _wpQueryButtonAppearance( card ) == HIDEBUTTON && checked( win, 200 ) );
    press( hab, nb, WPSETTINGS_DEFAULT );
    check( "Default: the system's, checked as such",
           _wpQueryButtonAppearance( card ) == DEFAULTBUTTON && _wpQueryMinWindow( card ) == MINWIN_DEFAULT
           && _wpQueryConcurrentView( card ) == CCVIEW_DEFAULT && checked( win, 201 ) && checked( win, 204 )
           && checked( win, 205 ) );
    check( "wpViewObject: the open Settings view surfaces", _wpViewObject( card, NULLHANDLE, OPEN_SETTINGS, 0 ) == frame );
    check( "wpMenuItemSelected: Settings", _wpMenuItemSelected( card, NULLHANDLE, WPMENUID_PROPERTIES ) );
    /* The General page: the title as it is typed, never empty. */
    WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 1 ) ), 0 );
    gen = page_window( nb, 1 );
    type_text( hab, gen, 100, "Renamed card" );
    check( "General page: the title typed", strcmp( _wpQueryTitle( card ), "Renamed card" ) == 0 );
    check( "General page: no package line for the user's object", WinWindowFromID( gen, 102 ) == NULLHANDLE );
    type_text( hab, gen, 100, "" );
    check( "General page: an empty title is not taken", strcmp( _wpQueryTitle( card ), "Renamed card" ) == 0 );
    press( hab, nb, WPSETTINGS_UNDO );
    check( "General page: Undo", strcmp( _wpQueryTitle( card ), "Settings card" ) == 0 );
    press( hab, nb, WPSETTINGS_DEFAULT );
    check( "General page: Default, the class's title",
           strcmp( _wpQueryTitle( card ), _wpclsQueryTitle( (M_WPObject *)_somGetClass( card ) ) ) == 0 );
    _wpSetTitle( card, "Settings card" );
    check( "wpClose: the Settings view closed", _wpClose( card ) && !WinIsWindow( hab, frame )
           && !_wpFindUseItem( card, USAGE_OPENVIEW, NULL ) );
    /* Kept with the object's state. */
    _wpSetMinWindow( card, MINWIN_VIEWER );
    _wpSetButtonAppearance( card, HIDEBUTTON );
    h = _wpQueryHandle( card );
    _somFree( card );
    card = _wpclsQueryObject( _WPObject, h );
    check( "wpRestoreState: button appearance and minimize behaviour kept",
           card && _wpQueryMinWindow( card ) == MINWIN_VIEWER && _wpQueryButtonAppearance( card ) == HIDEBUTTON );
    if( card ) _wpFree( card );
    owned_card_checks( hab );
}

/* Note's own page from a dialog resource, no Window page, insertion first
 * and last, Help and Undo on a program's page; NOSETTINGS. */
static void own_page_checks( HAB hab )
{
    Note    *note = (Note *)_wpclsNew( _Note, "Settings note", "", NULL, FALSE );
    PAGEINFO pi;
    HWND     frame, nb, text, last;
    if( !note ) { check( "settings: a Note", FALSE ); return; }
    frame = _wpOpen( note, NULLHANDLE, OPEN_SETTINGS, 0 );
    pump( hab );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "wpAddSettingsPages: the class's dialog page above General, no Window page",
           nb && pages( nb ) == 2 && tab_is( nb, 0, "Text" ) && tab_is( nb, 1, "General" ) && note_page_inits == 1 );
    if( !nb ) { _wpFree( note ); return; }
    text = page_window( nb, 0 );
    memset( &pi, 0, sizeof( pi ) );
    pi.cb = sizeof( pi );
    check( "wpInsertSettingsPage: 0 without a window or a dialog",
           _wpInsertSettingsPage( note, nb, &pi ) == 0 && pages( nb ) == 2 );
    pi.hwndPage = last = WinCreateWindow( nb, WC_STATIC, "Last", SS_TEXT, 0, 0, 100, 40, nb, HWND_TOP, 0, NULL, NULL );
    pi.usPageInsertFlags = BKA_LAST;
    pi.pszName = "Last";
    check( "wpInsertSettingsPage: BKA_LAST puts it at the end",
           _wpInsertSettingsPage( note, nb, &pi ) != 0 && pages( nb ) == 3 && tab_is( nb, 2, "Last" ) );
    _wpDisplayHelp( note, 100, "WPHELP.HLP" );
    press( hab, nb, WPSETTINGS_HELP );
    check( "Help: the top page's panel", find_top( hab, "Help - Programs" ) != NULLHANDLE );
    press( hab, nb, WPSETTINGS_UNDO );
    check( "Undo: a command to the class's page, which stays", note_page_undos == 1 && WinIsWindow( hab, text ) );
    command( hab, last, WPSETTINGS_HELP );
    check( "Help: a page without a panel shows the object's", find_top( hab, "Help - Objects" ) != NULLHANDLE );
    WinSendMsg( frame, WM_CLOSE, 0, 0 );
    check( "WM_CLOSE: the Settings view gone", !WinIsWindow( hab, frame ) && !_wpFindUseItem( note, USAGE_OPENVIEW, NULL ) );
    _wpSetStyle( note, _wpQueryStyle( note ) | OBJSTYLE_NOSETTINGS );
    {
        HWND menu = _wpDisplayMenu( note, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        check( "OBJSTYLE_NOSETTINGS: no Settings item, no view",
               menu && !(BOOL)LONGFROMMR( WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_PROPERTIES, FALSE ), 0 ) )
               && _wpOpen( note, NULLHANDLE, OPEN_SETTINGS, 0 ) == NULLHANDLE );
        if( menu ) WinDestroyWindow( menu );
    }
    _wpFree( note );
}

/* wpQueryAssociatedProgram's *pulHowMatched: 2 by type, 1 by a name
 * filter (the Workplace Shell Reference). */
static void assoc_match_checks( void )
{
    WPProgram *by_type = (WPProgram *)_wpclsNew( _WPProgram, "Assoc by type",
                                                 "EXENAME=C:\\T.EXE;ASSOCTYPE=COBOL Code", NULL, FALSE );
    WPProgram *by_name = (WPProgram *)_wpclsNew( _WPProgram, "Assoc by name",
                                                 "EXENAME=C:\\N.EXE;ASSOCFILTER=*.WPSASSOC", NULL, FALSE );
    WPObject  *typed, *named, *prog;
    ULONG      how = 0;
    make_file( "ASSOC1.C", "x" );
    make_file( "ASSOC2.WPSASSOC", "x" );
    typed = _wpclsQueryObjectFromPath( _WPFileSystem, "ASSOC1.C" );
    named = _wpclsQueryObjectFromPath( _WPFileSystem, "ASSOC2.WPSASSOC" );
    if( typed ) _wpSetType( (WPFileSystem *)typed, "COBOL Code", NULL );
    prog = typed ? _wpQueryAssociatedProgram( (WPDataFile *)typed, OPEN_DEFAULT, &how, NULL, 0, (PSZ)-1 ) : NULL;
    check( "wpQueryAssociatedProgram: matched by type (*pulHowMatched 2)", prog == (WPObject *)by_type && how == 2 );
    how = 0;
    prog = named ? _wpQueryAssociatedProgram( (WPDataFile *)named, OPEN_DEFAULT, &how, NULL, 0, (PSZ)-1 ) : NULL;
    check( "wpQueryAssociatedProgram: matched by a name filter (*pulHowMatched 1)", prog == (WPObject *)by_name && how == 1 );
    if( typed ) { _wpUnlockObject( typed ); _wpDelete( typed, 0 ); }
    if( named ) { _wpUnlockObject( named ); _wpDelete( named, 0 ); }
    if( by_type ) _wpFree( (WPObject *)by_type );
    if( by_name ) _wpFree( (WPObject *)by_name );
}

/* The file's contents as wpQueryPointerFromContents gives them equal
 * `text` (its length first). */
static BOOL contents_are( WPObject *file, const char *text )
{
    PVOID p = _wpQueryPointerFromContents( (WPDataFile *)file );
    BOOL  same = p && *(PULONG)p == strlen( text ) && memcmp( (PBYTE)p + sizeof( ULONG ), text, strlen( text ) ) == 0;
    if( p ) DosFreeMem( p );
    return( same );
}

/* WPDataFile's own methods (round nine S3, the Workplace Shell Reference):
 * its associated program's icon, its contents as shared memory and from
 * the clipboard. */
static void datafile_methods_checks( HAB hab )
{
    HPOINTER   icon = WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONQUESTION, FALSE );
    WPProgram *prog = (WPProgram *)_wpclsNew( _WPProgram, "Assoc icon", "EXENAME=C:\\I.EXE;ASSOCFILTER=*.WPSICON", NULL, FALSE );
    WPObject  *file;
    PVOID      block = NULL;
    char       full[CCHMAXPATH];
    ULONG      cb;
    if( prog ) _wpSetIcon( (WPObject *)prog, icon );
    make_file( "ASSOC3.WPSICON", "hello" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "ASSOC3.WPSICON" );
    if( !prog || !file ) { check( "WPDataFile: a program and a file", FALSE ); return; }
    check( "wpQueryAssociatedFileIcon: the associated program's icon",
           _wpQueryAssociatedFileIcon( (WPDataFile *)file ) == icon );
    check( "wpSetAssociatedFileIcon: a file of no known type shows its program's icon", _wpQueryIcon( file ) == icon );
    check( "wpSetAssociatedFileIcon: a type with an icon of its own keeps that",
           _wpSetType( (WPFileSystem *)file, "Plain Text", NULL ) && _wpQueryIcon( file ) != icon );
    check( "wpSetAssociatedFileIcon: a rename leaving the program's filter drops its icon",
           _wpSetType( (WPFileSystem *)file, "", NULL ) && _wpQueryIcon( file ) == icon
           && _wpSetRealName( (WPFileSystem *)file, "ASSOC3.WPSNONE" ) && _wpQueryIcon( file ) != icon
           && _wpQueryAssociatedFileIcon( (WPDataFile *)file ) == NULLHANDLE );
    check( "wpQueryHandleFromContents / wpSetContentsFromHandle: abstract",
           _wpQueryHandleFromContents( (WPDataFile *)file ) == NULLHANDLE
           && !_wpSetContentsFromHandle( (WPDataFile *)file, (LHANDLE)1 ) );
    check( "wpQueryPointerFromContents: the length, then the bytes", contents_are( file, "hello" ) );
    if( DosAllocSharedMem( &block, NULL, 64, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE ) == NO_ERROR ) {
        *(PULONG)block = 8;
        memcpy( (PBYTE)block + sizeof( ULONG ), "goodbye!", 8 );
        /* Its extended attributes kept: the .TYPE set before the write. */
        check( "wpSetContentsFromPointer: the file rewritten, its .TYPE kept",
               _wpSetType( (WPFileSystem *)file, "COBOL Code", NULL ) && _wpSetContentsFromPointer( (WPDataFile *)file, block )
               && contents_are( file, "goodbye!" ) && _wpQueryFilename( (WPFileSystem *)file, full, TRUE )
               && wrp_wps_read_ea( full, ".TYPE", &cb ) != NULL );
        /* A length past the block's committed pages is refused. */
        *(PULONG)block = 0x10000;
        check( "wpSetContentsFromPointer: a length past the memory, or none, refused",
               !_wpSetContentsFromPointer( (WPDataFile *)file, block ) && !_wpSetContentsFromPointer( (WPDataFile *)file, NULL )
               && contents_are( file, "goodbye!" ) );
        DosFreeMem( block );
    }
    block = NULL;
    if( DosAllocSharedMem( &block, NULL, 16, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE ) == NO_ERROR
        && WinOpenClipbrd( hab ) ) {
        strcpy( (char *)block, "from the clip" );
        WinEmptyClipbrd( hab );
        WinSetClipbrdData( hab, (ULONG)(ULONG_PTR)block, CF_TEXT, CFI_POINTER );
        WinCloseClipbrd( hab );
    }
    check( "wpRenderFromClipboard: the clipboard's text written to the file",
           _wpRenderFromClipboard( (WPDataFile *)file, CF_TEXT ) && contents_are( file, "from the clip" ) );
    check( "wpRenderFromClipboard: a format it cannot write refused",
           !_wpRenderFromClipboard( (WPDataFile *)file, CF_BITMAP ) && contents_are( file, "from the clip" ) );
    _wpUnlockObject( file );
    _wpDelete( file, 0 );
    _wpFree( (WPObject *)prog );
}

/* How many spool files match `pattern`, and how many pages the last
 * found holds ("/Type /Page " objects). */
static ULONG spooled( const char *pattern, ULONG *pages )
{
    static char  pdf[65536];
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 found;
    ULONG        n = 1, files = 0, got = 0, action, i;
    HFILE        h;
    char         path[CCHMAXPATH];
    *pages = 0;
    if( DosFindFirst( (PSZ)pattern, &dir, FILE_NORMAL, &found, sizeof( found ), &n, FIL_STANDARD ) != NO_ERROR ) return( 0 );
    do {
        files++;
        sprintf( path, "C:\\SPOOL\\%s", found.achName );
        n = 1;
    } while( DosFindNext( dir, &found, sizeof( found ), &n ) == NO_ERROR );
    DosFindClose( dir );
    if( DosOpen( path, &h, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) {
        DosRead( h, pdf, sizeof( pdf ), &got );
        DosClose( h );
    }
    for( i = 0; i + 12 <= got; i++ ) if( memcmp( pdf + i, "/Type /Page ", 12 ) == 0 ) ( *pages )++;
    return( files );
}

/* A metafile printed (ADR-0212 step 4): recorded and saved here, played
 * on one page of the PDF printer by wpPrintMetaFile; a .MET file that is
 * no metafile of Warpine's prints nothing. */
static void metafile_print_checks( PRINTDEST *pd )
{
    HAB          hab = WinQueryAnchorBlock( HWND_DESKTOP );
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    HDC          hdc;
    HPS          hps;
    HMF          hmf;
    POINTL       p;
    WPObject    *meta, *other;
    ULONG        pages = 0;
    memset( &dop, 0, sizeof( dop ) );
    dop.pszDriverName = "DISPLAY";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    GpiSetColor( hps, CLR_BLUE );
    p.x = 100; p.y = 100; GpiMove( hps, &p );
    p.x = 400; p.y = 300; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    hmf = DevCloseDC( hdc );
    DosDelete( "PRINTME.MET" );
    make_file( "NOTONE.MET", "not a metafile" );
    meta = GpiSaveMetaFile( hmf, "PRINTME.MET" ) ? _wpclsQueryObjectFromPath( _WPFileSystem, "PRINTME.MET" ) : NULL;
    other = _wpclsQueryObjectFromPath( _WPFileSystem, "NOTONE.MET" );
    if( !meta || !other ) { check( "print: a saved metafile and another file", FALSE ); return; }
    check( "wpPrintObject: a metafile played on one page of a PDF in C:\\SPOOL",
           ( _wpFilterPopupMenu( meta, CTXT_OPEN, NULLHANDLE, FALSE ) & CTXT_PRINT )
           && _wpPrintObject( meta, pd, 0 ) && spooled( "C:\\SPOOL\\PRINTME_MET-*.PDF", &pages ) == 1 && pages == 1 );
    check( "wpPrintMetaFile: a file that is no metafile, or no printer, prints nothing",
           !_wpPrintObject( other, pd, 0 ) && !_wpPrintMetaFile( (WPFileSystem *)meta, NULL )
           && spooled( "C:\\SPOOL\\NOTONE_MET-*.PDF", &pages ) == 0 );
    _wpUnlockObject( meta );
    _wpUnlockObject( other );
    _wpDelete( meta, 0 );
    _wpDelete( other, 0 );
}

/* libwps's next printed line (its wpsint.h). */
ULONG wrp_wps_print_line( const char *text, ULONG len, ULONG cp, LONG cols, char *line, LONG *n, ULONG *end );

/* Whether `text` in codepage `cp` prints as `want`, the lines of `cols`
 * columns ended by '|', a page by '^'. */
static BOOL prints_as( const char *text, ULONG cp, LONG cols, const char *want )
{
    char   got[256], line[512];
    ULONG  len = (ULONG)strlen( text ), i = 0, end = 0, at = 0;
    LONG   n;
    while( i < len && at < 128 ) {
        i += wrp_wps_print_line( text + i, len - i, cp, cols, line, &n, &end );
        memcpy( got + at, line, n );
        at += (ULONG)n;
        got[at++] = end == 3 ? '^' : '|';
    }
    got[at] = '\0';
    return( strcmp( got, want ) == 0 );
}

static void print_line_checks( void )
{
    /* Two letters of codepage 932, the second's trail byte a backslash's. */
    check( "print: a line ends between double-byte characters",
           prints_as( "\x83\x41\x83\x5C\x83\x41", 932, 5, "\x83\x41\x83\x5C|\x83\x41|" )
           && prints_as( "a\x83\x41\x83\x5C", 932, 4, "a\x83\x41|\x83\x5C|" ) );
    check( "print: ... and between UTF-8's",
           prints_as( "\xE3\x82\xA2\xE3\x82\xBD\xC3\xA9x", 1208, 5, "\xE3\x82\xA2\xE3\x82\xBD\xC3\xA9|x|" ) );
    check( "print: a character cut short is a byte, the line's end kept",
           prints_as( "a\x83\nb", 932, 5, "a\x83|b|" ) && prints_as( "\xE3\x82", 1208, 5, "\xE3\x82|" )
           && prints_as( "\x83\x41", 437, 1, "\x83\x41|" ) );
    check( "print: tabs, pages, and a line as wide as the page",
           prints_as( "a\tb\fc", 437, 20, "a       b^c|" ) && prints_as( "abcd\nef", 437, 4, "abcd|ef|" ) );
}

/* The pop-up menu's Print (round nine S4): a plain text file printed on
 * the PDF printer, a form feed starting its second page. */
static void print_checks( void )
{
    PRINTDEST    pd;
    DEVOPENSTRUC dop;
    WPObject    *text, *other;
    ULONG        pages = 0;
    memset( &dop, 0, sizeof( dop ) );
    dop.pszLogAddress = "PDF";
    dop.pszDriverName = "PDF";
    memset( &pd, 0, sizeof( pd ) );
    pd.cb = sizeof( pd );
    pd.lType = OD_QUEUED;
    pd.pszToken = "*";
    pd.lCount = 2;
    pd.pdopData = (PDEVOPENDATA)&dop;
    print_line_checks();
    make_file( "PRINTME.TXT", "The first page\r\n\tindented\r\n\fThe second page\r\n" );
    make_file( "PRINTME.CBL", "x" );
    text = _wpclsQueryObjectFromPath( _WPFileSystem, "PRINTME.TXT" );
    other = _wpclsQueryObjectFromPath( _WPFileSystem, "PRINTME.CBL" );
    if( !text || !other ) { check( "print: two files", FALSE ); return; }
    _wpSetType( (WPFileSystem *)other, "COBOL Code", NULL );
    check( "Print: on a plain text file's menu, not on another type's",
           ( _wpFilterPopupMenu( text, CTXT_OPEN, NULLHANDLE, FALSE ) & CTXT_PRINT )
           && !( _wpFilterPopupMenu( other, CTXT_OPEN, NULLHANDLE, FALSE ) & CTXT_PRINT ) );
    check( "wpPrintObject: a plain text file printed, its two pages in a PDF in C:\\SPOOL",
           _wpPrintObject( text, &pd, 0 ) && spooled( "C:\\SPOOL\\PRINTME_TXT-*.PDF", &pages ) == 1 && pages == 2 );
    check( "wpPrintObject: another type, or no printer, prints nothing",
           !_wpPrintObject( other, &pd, 0 ) && !_wpPrintPlainTextFile( (WPFileSystem *)text, NULL )
           && spooled( "C:\\SPOOL\\PRINTME_CBL-*.PDF", &pages ) == 0 );
    check( "Print from the menu: on the PDF printer",
           _wpMenuItemSelected( text, NULLHANDLE, WPMENUID_PRINT ) && spooled( "C:\\SPOOL\\PRINTME_TXT-*.PDF", &pages ) == 2 );
    _wpUnlockObject( text );
    _wpUnlockObject( other );
    _wpDelete( text, 0 );
    _wpDelete( other, 0 );
    metafile_print_checks( &pd );
}

/* The Program page above WPObject's. */
static void program_page_checks( HAB hab )
{
    WPProgram   *prog = (WPProgram *)_wpclsNew( _WPProgram, "Settings program",
                                                "EXENAME=C:\\X.EXE;PARAMETERS=-a;STARTUPDIR=C:\\;SET MODE=1;SET LANGUAGE=ja_JP", NULL, FALSE );
    HWND         frame, nb, page;
    char         buf[400], exe[CCHMAXPATH];
    PPROGDETAILS pd = (PPROGDETAILS)buf;
    ULONG        cb = sizeof( buf );
    if( !prog ) { check( "settings: a program", FALSE ); return; }
    frame = _wpViewObject( prog, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "WPProgram: Program, Session, Association, Window and General pages",
           nb && pages( nb ) == 5 && tab_is( nb, 0, "Program" ) && tab_is( nb, 1, "Session" )
           && tab_is( nb, 2, "Association" ) && tab_is( nb, 3, "Window" ) && tab_is( nb, 4, "General" ) );
    page = nb ? page_window( nb, 0 ) : NULLHANDLE;
    exe[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 300, sizeof( exe ), exe );
    check( "Program page: the program's path", strcmp( exe, "C:\\X.EXE" ) == 0 );
    if( page ) type_text( hab, page, 301, "-b" );
    check( "Program page: parameters as they are typed",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->pszParameters && strcmp( pd->pszParameters, "-b" ) == 0 );
    /* Its languages are its environment's LANGUAGE (ADR-0236). */
    exe[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 303, sizeof( exe ), exe );
    check( "Program page: the program's own language", strcmp( exe, "ja_JP" ) == 0 );
    if( page ) type_text( hab, page, 303, "zh_TW:ja" );
    cb = sizeof( buf );
    check( "Program page: languages are kept with the other variables",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->pszEnvironment
           && memcmp( pd->pszEnvironment, "MODE=1\0LANGUAGE=zh_TW:ja\0", sizeof( "MODE=1\0LANGUAGE=zh_TW:ja\0" ) ) == 0 );
    if( nb ) press( hab, nb, WPSETTINGS_DEFAULT );
    cb = sizeof( buf );
    check( "Program page: Default gives it its user's languages",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->pszEnvironment && memcmp( pd->pszEnvironment, "MODE=1\0", sizeof( "MODE=1\0" ) ) == 0 );
    cb = sizeof( buf );
    check( "Program page: Default clears the parameters and directory",
           _wpQueryProgDetails( prog, pd, &cb ) && ( !pd->pszParameters || !pd->pszParameters[0] )
           && ( !pd->pszStartupDir || !pd->pszStartupDir[0] ) && strcmp( pd->pszExecutable, "C:\\X.EXE" ) == 0 );
    if( nb ) press( hab, nb, WPSETTINGS_UNDO );
    cb = sizeof( buf );
    check( "Program page: Undo",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->pszParameters && strcmp( pd->pszParameters, "-a" ) == 0
           && pd->pszStartupDir && strcmp( pd->pszStartupDir, "C:\\" ) == 0
           && pd->pszEnvironment && memcmp( pd->pszEnvironment, "MODE=1\0LANGUAGE=ja_JP\0", sizeof( "MODE=1\0LANGUAGE=ja_JP\0" ) ) == 0 );
    /* The Session page (round six): the session type and start state. */
    page = nb ? page_window( nb, 1 ) : NULLHANDLE;
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 701, BN_CLICKED ), 0 );
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 712, BN_CLICKED ), 0 );
        pump( hab );
    }
    cb = sizeof( buf );
    check( "Session page: an OS/2 window, started maximized",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->progt.progc == PROG_WINDOWABLEVIO
           && ( pd->swpInitial.fl & SWP_MAXIMIZE ) != 0 );
    if( nb ) { WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 1 ) ), 0 ); press( hab, nb, WPSETTINGS_DEFAULT ); }
    cb = sizeof( buf );
    check( "Session page: Default, the program's own session, started as opened",
           _wpQueryProgDetails( prog, pd, &cb ) && pd->progt.progc == PROG_DEFAULT
           && !( pd->swpInitial.fl & ( SWP_MINIMIZE | SWP_MAXIMIZE ) ) );
    /* The Association page: a type and a name filter added and removed. */
    page = nb ? page_window( nb, 2 ) : NULLHANDLE;
    if( page ) {
        WinSendDlgItemMsg( page, 800, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
        command( hab, page, 802 );
        WinSetDlgItemText( page, 804, "*.TXT" );
        command( hab, page, 806 );
        WinSetDlgItemText( page, 804, "*.DOC" );
        command( hab, page, 806 );
    }
    check( "Association page: a type added (ASSOCTYPE)",
           _wpQueryAssociationType( prog ) && strcmp( _wpQueryAssociationType( prog ), "Plain Text" ) == 0 );
    check( "Association page: two name filters added (ASSOCFILTER)",
           _wpQueryAssociationFilter( prog ) && strcmp( _wpQueryAssociationFilter( prog ), "*.TXT,*.DOC" ) == 0 );
    if( page ) {
        WinSendDlgItemMsg( page, 805, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
        command( hab, page, 807 );
    }
    check( "Association page: a filter removed",
           _wpQueryAssociationFilter( prog ) && strcmp( _wpQueryAssociationFilter( prog ), "*.DOC" ) == 0 );
    _wpClose( prog );
    _wpFree( prog );
    assoc_match_checks();
    datafile_methods_checks( hab );
    print_checks();
}

/* The first record of a view's container. */
static const char *first_record( HWND frame )
{
    HWND            cnr = WinWindowFromID( WinWindowFromID( frame, FID_CLIENT ), 1 );
    PMINIRECORDCORE r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
    return( r && r != (PMINIRECORDCORE)-1 && r->pszIcon ? r->pszIcon : "" );
}

/* A folder's sort: its setup keys kept with its state, the Sort page, the
 * views sorted, wpQueryFldrSort / wpSetFldrSort. */
static void sort_page_checks( HAB hab )
{
    char          full[CCHMAXPATH], item[40];
    WPFolder     *dir;
    HWND          frame, view, nb, page;
    PSORTFASTINFO info;
    SORTFASTINFO  copy;
    ULONG         by_title, by_size;
    int           i, n;
    DosCreateDir( "WPSSORT", NULL );
    make_file( "WPSSORT\\a.txt", "the longest of the two files" );
    make_file( "WPSSORT\\b.txt", "short" );
    DosQueryPathInfo( "WPSSORT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "settings: a folder", FALSE ); return; }
    info = (PSORTFASTINFO)_wpQueryFldrSort( dir, 0, 0 );
    by_title = info ? info->FieldOffset : 0;
    check( "wpQueryFldrSort: by the title, no comparison function", info && !info->pfnCompare && info->Class == _WPFileSystem );
    view = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    check( "a view sorted by title", view && strcmp( first_record( view ), "a.txt" ) == 0 );
    frame = _wpOpen( dir, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "WPFolder: View (three pages), Include, Sort, Background, Menu, File (three pages), Window and General pages",
           nb && pages( nb ) == 12 && tab_is( nb, 0, "View" ) && tab_is( nb, 3, "Include" ) && tab_is( nb, 4, "Sort" )
           && tab_is( nb, 5, "Background" ) && tab_is( nb, 6, "Menu" ) && tab_is( nb, 7, "File" ) && tab_is( nb, 10, "Window" )
           && tab_is( nb, 11, "General" ) );
    page = nb ? page_window( nb, 4 ) : NULLHANDLE;
    n = page ? (int)(LONG)LONGFROMMR( WinSendDlgItemMsg( page, 400, LM_QUERYITEMCOUNT, 0, 0 ) ) : 0;
    item[0] = '\0';
    if( page ) WinSendDlgItemMsg( page, 400, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( item ) ), MPFROMP( item ) );
    check( "Sort page: the sortable fields, Title first, Title chosen",
           n >= 4 && strcmp( item, "Title" ) == 0
           && (LONG)LONGFROMMR( WinSendDlgItemMsg( page, 400, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) ) == 0
           && !checked( page, 401 ) );
    for( i = 0; i < n; i++ ) {
        WinSendDlgItemMsg( page, 400, LM_QUERYITEMTEXT, MPFROM2SHORT( i, sizeof( item ) ), MPFROMP( item ) );
        if( strcmp( item, "Size" ) == 0 ) break;
    }
    if( page && i < n ) WinSendDlgItemMsg( page, 400, LM_SELECTITEM, MPFROMSHORT( i ), MPFROMSHORT( TRUE ) );
    pump( hab );
    info = (PSORTFASTINFO)_wpQueryFldrSort( dir, 0, 0 );
    by_size = info ? info->FieldOffset : 0;
    check( "Sort page: by size, the open view sorted again",
           i < n && by_size != by_title && view && strcmp( first_record( view ), "b.txt" ) == 0 );
    if( page ) WinSendDlgItemMsg( page, 401, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
    pump( hab );
    check( "Sort page: always maintain the order", page && checked( page, 401 ) );
    if( nb ) { WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 4 ) ), 0 ); press( hab, nb, WPSETTINGS_DEFAULT ); }
    info = (PSORTFASTINFO)_wpQueryFldrSort( dir, 0, 0 );
    check( "Sort page: Default, by title again", info && info->FieldOffset == by_title && !checked( page, 401 )
           && strcmp( first_record( view ), "a.txt" ) == 0 );
    /* Round nine S5: the class it sorts by, and the view a choice sorts. */
    {
        char cls[40] = "";
        LONG classes = page ? (LONG)LONGFROMMR( WinSendDlgItemMsg( page, 402, LM_QUERYITEMCOUNT, 0, 0 ) ) : 0;
        LONG sel = page ? (LONG)LONGFROMMR( WinSendDlgItemMsg( page, 402, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) ) : -1;
        if( page && sel >= 0 ) WinSendDlgItemMsg( page, 402, LM_QUERYITEMTEXT, MPFROM2SHORT( sel, sizeof( cls ) ), MPFROMP( cls ) );
        check( "Sort page: the sort classes, WPFileSystem chosen, both views chosen",
               classes >= 3 && strcmp( cls, "WPFileSystem" ) == 0 && checked( page, 405 ) && !checked( page, 403 ) );
        for( i = 0; page && i < classes; i++ ) {
            WinSendDlgItemMsg( page, 402, LM_QUERYITEMTEXT, MPFROM2SHORT( i, sizeof( cls ) ), MPFROMP( cls ) );
            if( strcmp( cls, "WPDataFile" ) == 0 ) break;
        }
        if( page && i < classes ) WinSendDlgItemMsg( page, 402, LM_SELECTITEM, MPFROMSHORT( i ), MPFROMSHORT( TRUE ) );
        pump( hab );
        check( "Sort page: WPDataFile chosen, the folder's sort class",
               i < classes && _wpQueryFldrSortClass( dir ) == (M_WPObject *)_WPDataFile );
        /* The details view alone by size: the icon view keeps its title. */
        if( page ) { WinSendDlgItemMsg( page, 404, BM_CLICK, MPFROMSHORT( TRUE ), 0 ); pump( hab ); }
        n = page ? (int)(LONG)LONGFROMMR( WinSendDlgItemMsg( page, 400, LM_QUERYITEMCOUNT, 0, 0 ) ) : 0;
        for( i = 0; i < n; i++ ) {
            WinSendDlgItemMsg( page, 400, LM_QUERYITEMTEXT, MPFROM2SHORT( i, sizeof( item ) ), MPFROMP( item ) );
            if( strcmp( item, "Size" ) == 0 ) break;
        }
        if( page && i < n ) WinSendDlgItemMsg( page, 400, LM_SELECTITEM, MPFROMSHORT( i ), MPFROMSHORT( TRUE ) );
        pump( hab );
        {
            PSORTFASTINFO icon = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_CONTENTS, 0 );
            ULONG         icon_at = icon ? icon->FieldOffset : 0;
            PSORTFASTINFO det = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_DETAILS, 0 );
            check( "Sort page: the details view alone sorted by size, the icon view still by title",
                   checked( page, 404 ) && i < n && det && det->FieldOffset == by_size && icon_at == by_title
                   && strcmp( first_record( view ), "a.txt" ) == 0 );
        }
        if( nb ) { WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 4 ) ), 0 ); press( hab, nb, WPSETTINGS_UNDO ); }
        info = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_DETAILS, 0 );
        check( "Sort page: Undo, the class and both views as the page found them",
               _wpQueryFldrSortClass( dir ) == (M_WPObject *)_WPFileSystem && info && info->FieldOffset == by_title );
    }
    copy.pfnCompare = NULL;
    copy.FieldOffset = by_size;
    copy.Class = _WPFileSystem;
    check( "wpSetFldrSort: by a field's offset", _wpSetFldrSort( dir, &copy, 0, 0 ) && strcmp( first_record( view ), "b.txt" ) == 0 );
    copy.FieldOffset = 0xFFFF;
    check( "wpSetFldrSort: no field there", !_wpSetFldrSort( dir, &copy, 0, 0 ) );
    check( "wpSetup: DEFAULTSORT=0 and ALWAYSSORT=YES",
           _wpSetup( dir, "DEFAULTSORT=0;ALWAYSSORT=YES" ) && strcmp( first_record( view ), "a.txt" ) == 0 );
    _wpClose( dir );
    check( "wpDelete: the sort folder", _wpDelete( dir, 0 ) == OK_DELETE && !exists( "WPSSORT" ) );
}

/* WinSetFileIcon and WinSaveObject (round seven K7): a file's own icon
 * set from bytes, its .ICON EA (EAT_ICON) read back and shown by
 * WinLoadFileIcon, cleared; refusals; a file's object saved. */
static void file_icon_and_save_checks( void )
{
    unsigned char icon[160], *ea;
    ICONINFO      info;
    ULONG         cb = 0;
    char          full[CCHMAXPATH];
    HOBJECT       h;
    HPOINTER      ptr;
    memset( icon, 0, sizeof( icon ) );
    icon[0] = 'I'; icon[1] = 'C';               /* a 16 x 16 monochrome icon */
    icon[2] = 26;
    icon[10] = 32;                              /* the bits' offset */
    icon[14] = 12;
    icon[18] = 16;
    icon[20] = 32;                              /* both masks */
    icon[22] = 1;
    icon[24] = 1;
    icon[29] = icon[30] = icon[31] = 0xFF;
    make_file( "WPSICON.TXT", "icon" );
    DosQueryPathInfo( "WPSICON.TXT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    memset( &info, 0, sizeof( info ) );
    info.cb = sizeof( info );
    info.fFormat = ICON_DATA;
    info.cbIconData = sizeof( icon );
    info.pIconData = icon;
    check( "WinSetFileIcon: ICON_DATA", WinSetFileIcon( full, &info ) );
    ea = wrp_wps_read_ea( full, ".ICON", &cb );
    check( "WinSetFileIcon: the .ICON EA, EAT_ICON and the icon",
           ea && cb == 4 + sizeof( icon ) && ea[0] == 0xF9 && ea[1] == 0xFF && memcmp( ea + 4, icon, sizeof( icon ) ) == 0 );
    if( ea ) SOMFree( ea );
    ptr = WinLoadFileIcon( full, FALSE );
    check( "WinLoadFileIcon: the file's own icon", ptr != NULLHANDLE );
    if( ptr ) WinFreeFileIcon( ptr );
    info.cbIconData = 8;
    check( "WinSetFileIcon: bytes that are no icon refused", !WinSetFileIcon( full, &info ) );
    info.fFormat = ICON_RESOURCE;
    check( "WinSetFileIcon: ICON_RESOURCE refused", !WinSetFileIcon( full, &info ) );
    info.fFormat = ICON_CLEAR;
    check( "WinSetFileIcon: ICON_CLEAR removes the EA",
           WinSetFileIcon( full, &info ) && !wrp_wps_read_ea( full, ".ICON", &cb ) );
    h = WinQueryObject( full );
    check( "WinSaveObject: a file's object saved, no object not",
           h && WinSaveObject( h, FALSE ) && WinSaveObject( h, TRUE ) && !WinSaveObject( NULLHANDLE, FALSE ) );
    DosDelete( "WPSICON.TXT" );
}

/* libwps: the sort fields of a folder's sort class (wpsint.h). */
ULONG wrp_wps_sort_fields( void *folder, PSZ *titles, PULONG offsets, ULONG max );
extern int note_sorts;

/* The titles of a view's records in their order, comma-separated. */
static void record_order( HWND frame, char *out, ULONG cb )
{
    HWND            cnr = WinWindowFromID( WinWindowFromID( frame, FID_CLIENT ), 1 );
    PMINIRECORDCORE r;
    out[0] = '\0';
    for( r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
         r && r != (PMINIRECORDCORE)-1;
         r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        if( strlen( out ) + strlen( r->pszIcon ? r->pszIcon : "" ) + 2 > cb ) break;
        if( out[0] ) strcat( out, "," );
        strcat( out, r->pszIcon ? r->pszIcon : "" );
    }
}

/* The index of field `title` among a folder's sort fields, its offset at
 * *offset; the count when there is none. */
static ULONG sort_field( WPFolder *dir, const char *title, PULONG offset )
{
    PSZ   titles[16];
    ULONG offsets[16], n = wrp_wps_sort_fields( dir, titles, offsets, 16 ), i;
    for( i = 0; i < n && strcmp( titles[i], title ) != 0; i++ ) {}
    if( offset ) *offset = i < n ? offsets[i] : 0;
    return( i );
}

/* A folder's details class and Include criteria (round eight S2): the
 * details view shows the class's columns, one drawn by the class
 * (pfnOwnerDraw), objects of other classes without its data; the criteria
 * name its fields, compared by a field's pfnCompare or by type, joined by
 * "and" / "or". */
extern int note_draws, note_compares;
extern void ( *note_query_hook )( void );

/* Round nine S2: another thread asking for WPFileSystem's columns while
 * Note's query, on this thread, waits for it (1: its nine columns came
 * whole; 2: they did not; 0: it never answered). */
static HEV          columns_done;
static volatile int columns_ok, columns_in_time;

static void APIENTRY columns_query( ULONG_PTR unused )
{
    PCLASSFIELDINFO head = NULL, f;
    ULONG           size = 0, n, k = 0;
    (void)unused;
    n = _wpclsQueryDetailsInfo( (M_WPObject *)_WPFileSystem, &head, &size );
    for( f = head; f && k < 16; f = f->pNextFieldInfo ) k++;
    columns_ok = n == 9 && k == 9 && head && strcmp( (const char *)head->pTitleData, "Icon" ) == 0 ? 1 : 2;
    DosPostEventSem( columns_done );
}

static void ask_columns_thread( void )
{
    TID tid;
    if( DosCreateEventSem( NULL, &columns_done, 0, FALSE ) ) return;
    /* Answered while Note's query waits, not once it gave up. */
    if( DosCreateThread( &tid, columns_query, 0, 0, 65536 ) == NO_ERROR )
        columns_in_time = DosWaitEventSem( columns_done, 5000 ) == NO_ERROR;
}
BOOL wrp_wps_set_folder_criteria( void *folder, const char *text );
void wrp_wps_folder_criteria( void *folder, char *out, ULONG cb );

/* Whether details view `frame` has a column titled `title`, and its flags. */
static BOOL has_column( HWND frame, const char *title, PULONG fl )
{
    HWND       cnr = WinWindowFromID( WinWindowFromID( frame, FID_CLIENT ), 1 );
    PFIELDINFO f;
    for( f = (PFIELDINFO)WinSendMsg( cnr, CM_QUERYDETAILFIELDINFO, 0, MPFROMSHORT( CMA_FIRST ) );
         f && f != (PFIELDINFO)-1; f = (PFIELDINFO)WinSendMsg( cnr, CM_QUERYDETAILFIELDINFO, MPFROMP( f ), MPFROMSHORT( CMA_NEXT ) ) ) {
        if( f->pTitleData && strcmp( (const char *)f->pTitleData, title ) == 0 ) {
            if( fl ) *fl = f->flData;
            return( TRUE );
        }
    }
    return( FALSE );
}

/* Where libwps puts a record's details data: after the record and the
 * object's pointer (wpsint.h's WRP_WPS_DETAILS_OFFSET). */
#define DETAILS_AT ( sizeof( MINIRECORDCORE ) + sizeof( PVOID ) )

/* The PSZ at `offset` of the details data of `obj`'s record in view frame. */
static PSZ record_text( HWND frame, WPObject *obj, ULONG offset )
{
    HWND            cnr = WinWindowFromID( WinWindowFromID( frame, FID_CLIENT ), 1 );
    PMINIRECORDCORE r;
    for( r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) );
         r && r != (PMINIRECORDCORE)-1;
         r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) {
        if( (WPObject *)OBJECT_FROM_PREC( r ) == obj ) return( *(PSZ *)( (PBYTE)r + DETAILS_AT + offset ) );
    }
    return( (PSZ)"(no record)" );
}

static void details_class_checks( HAB hab )
{
    char      full[CCHMAXPATH], order[128], kept[64];
    WPFolder *dir;
    WPObject *alpha, *beta, *drawn;
    HWND      icons, details;
    ULONG     fl = 0, text_at = 0, start, now;
    QMSG      q;
    int       draws, compares;
    DosCreateDir( "WPSDCLS", NULL );
    make_file( "WPSDCLS\\a.txt", "the longest of the two files" );
    make_file( "WPSDCLS\\b.txt", "short" );
    DosQueryPathInfo( "WPSDCLS", FIL_QUERYFULLNAME, full, sizeof( full ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "details class: a folder", FALSE ); return; }
    alpha = (WPObject *)_wpclsNew( _Note, "Alpha", "TEXT=apple", dir, FALSE );
    beta = (WPObject *)_wpclsNew( _Note, "Beta", "TEXT=pear", dir, FALSE );
    drawn = (WPObject *)_wpclsNew( _Note, "Gamma", "TEXT=drawn by the class", dir, FALSE );
    if( alpha ) _wpAddToContent( dir, alpha );
    if( beta ) _wpAddToContent( dir, beta );
    if( drawn ) _wpAddToContent( dir, drawn );
    check( "wpQueryFldrDetailsClass: WPFileSystem at first", _wpQueryFldrDetailsClass( dir ) == _WPFileSystem );
    check( "wpSetFldrDetailsClass: NULL and a class not below WPObject refused",
           !_wpSetFldrDetailsClass( dir, NULL ) && !_wpSetFldrDetailsClass( dir, (M_WPObject *)_somGetClass( SOMClassMgrObject ) ) );
    icons = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    details = _wpOpen( dir, NULLHANDLE, OPEN_DETAILS, 0 );
    check( "details class: WPFileSystem's columns, no Text", details && has_column( details, "Size", NULL ) && !has_column( details, "Text", NULL ) );
    check( "DETAILSCLASS=Note: Note's columns in the open details view, Text drawn by the class",
           _wpSetup( dir, "DETAILSCLASS=Note" ) && _wpQueryFldrDetailsClass( dir ) == (M_WPObject *)_Note
           && has_column( details, "Text", &fl ) && ( fl & CFA_OWNER ) && !has_column( details, "Size", NULL ) );
    /* Round nine S2: Note's query, made for the view's columns, waits on
     * another thread's query; the lock round eight held across it made
     * that one wait for ever. */
    columns_ok = columns_in_time = 0;
    note_query_hook = ask_columns_thread;
    check( "details: a class's query waiting on another thread's ends, both chains whole",
           _wpSetFldrDetailsClass( dir, (M_WPObject *)_WPFileSystem ) && _wpSetFldrDetailsClass( dir, (M_WPObject *)_Note )
           && columns_in_time && columns_ok == 1 && has_column( details, "Text", NULL ) && has_column( details, "Title", NULL ) );
    note_query_hook = NULL;
    _wpSetFldrSortClass( dir, (M_WPObject *)_Note );
    sort_field( dir, "Text", &text_at );
    check( "details class: a note's record has its text, a file's none of Note's data",
           alpha && strcmp( record_text( details, alpha, text_at ) ? record_text( details, alpha, text_at ) : "", "apple" ) == 0
           && record_text( details, (WPObject *)_wpclsQueryObjectFromPath( _WPFileSystem, "WPSDCLS\\a.txt" ), text_at ) == NULL );
    /* The view paints: the class's procedure is called for its cells. */
    draws = note_draws;
    WinSetWindowPos( details, HWND_TOP, 40, 40, 400, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    WinInvalidateRect( details, NULL, TRUE );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &start, sizeof( start ) );
    do {
        while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
        DosSleep( 20 );
        DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof( now ) );
    } while( note_draws == draws && now - start < 3000 );
    check( "pfnOwnerDraw: called for the Text cells as the view paints", note_draws > draws );
    /* Criteria: Note's Text compared by its pfnCompare (by length). */
    compares = note_compares;
    check( "Include criteria: Text > abcd (by length) shows the longer notes only",
           wrp_wps_set_folder_criteria( dir, "Text > abcd" ) && note_compares > compares
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "Alpha,Gamma" ) == 0 ) );
    check( "Include criteria: a field the details class has not, or no comparison, refused and kept",
           !wrp_wps_set_folder_criteria( dir, "Size > 1" ) && !wrp_wps_set_folder_criteria( dir, "Text" )
           && !wrp_wps_set_folder_criteria( dir, "Text > a and Nosuch = 1" )
           && ( wrp_wps_folder_criteria( dir, kept, sizeof( kept ) ), strcmp( kept, "Text > abcd" ) == 0 ) );
    check( "Include criteria: or, and a WPObject field for every object",
           wrp_wps_set_folder_criteria( dir, "Text = apple or Title = b*" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "Alpha,b.txt,Beta" ) == 0 ) );
    /* Round nine S1: an object retitled past the criteria leaves the view,
     * and comes back when its title meets them again. */
    check( "Include criteria: a note retitled past them leaves the open view",
           beta && _wpSetTitle( beta, "Zeta" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "Alpha,b.txt" ) == 0 ) );
    check( "Include criteria: retitled to meet them again, it is shown again",
           beta && _wpSetTitle( beta, "Beta" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "Alpha,b.txt,Beta" ) == 0 ) );
    /* WPFileSystem's fields again: a number, a pattern, a date. */
    check( "wpSetFldrDetailsClass: back to WPFileSystem", _wpSetFldrDetailsClass( dir, (M_WPObject *)_WPFileSystem )
           && has_column( details, "Size", NULL ) && !has_column( details, "Text", NULL ) );
    check( "Include criteria: Size > 10 and Name = *.txt, the files' only (the notes fail a file's field)",
           wrp_wps_set_folder_criteria( dir, "size > 10 AND Name = *.txt" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "a.txt" ) == 0 ) );
    check( "Include criteria: a date before any file shows none, after 2000 every file",
           wrp_wps_set_folder_criteria( dir, "Last write date < 1999-12-31" )
           && ( record_order( icons, order, sizeof( order ) ), order[0] == '\0' )
           && wrp_wps_set_folder_criteria( dir, "Last write date >= 2000-01-01" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "a.txt,b.txt" ) == 0 ) );
    check( "Include criteria: a bad date or number refused",
           !wrp_wps_set_folder_criteria( dir, "Last write date < 1999-13-01" ) && !wrp_wps_set_folder_criteria( dir, "Size > -1" )
           && !wrp_wps_set_folder_criteria( dir, "Last write time = 25:00:00" ) );
    /* Round nine S5: a file's types and attributes are details fields. */
    {
        WPObject *a = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSDCLS\\a.txt" );
        WPObject *b = _wpclsQueryObjectFromPath( _WPFileSystem, "WPSDCLS\\b.txt" );
        if( a ) _wpSetType( (WPFileSystem *)a, "Plain Text\nC Code", NULL );
        check( "details: WPFileSystem's Type and Attributes columns",
               has_column( details, "Type", NULL ) && has_column( details, "Attributes", NULL ) );
        check( "Include criteria: Type = C Code, one of a file's types",
               a && b && wrp_wps_set_folder_criteria( dir, "Type = C Code" )
               && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "a.txt" ) == 0 ) );
        check( "Include criteria: Type <> C*, the file none of whose types matches",
               wrp_wps_set_folder_criteria( dir, "Type <> C*" )
               && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "b.txt" ) == 0 ) );
        check( "Include criteria: Attributes = *R*, a read-only file; its attribute cleared, it leaves the view",
               b && _wpSetAttr( (WPFileSystem *)b, FILE_READONLY ) && wrp_wps_set_folder_criteria( dir, "Attributes = *R*" )
               && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "b.txt" ) == 0 )
               && _wpSetAttr( (WPFileSystem *)b, FILE_NORMAL )
               && ( record_order( icons, order, sizeof( order ) ), order[0] == '\0' ) );
        if( a ) { _wpSetType( (WPFileSystem *)a, "", NULL ); _wpUnlockObject( a ); }
        if( b ) _wpUnlockObject( b );
    }
    check( "Include criteria: none again, every object",
           wrp_wps_set_folder_criteria( dir, "" )
           && ( record_order( icons, order, sizeof( order ) ), strcmp( order, "a.txt,Alpha,b.txt,Beta,Gamma" ) == 0 ) );
    if( alpha ) { _wpDeleteFromContent( dir, alpha ); _wpFree( alpha ); }
    if( beta ) { _wpDeleteFromContent( dir, beta ); _wpFree( beta ); }
    if( drawn ) { _wpDeleteFromContent( dir, drawn ); _wpFree( drawn ); }
    _wpClose( dir );
    check( "wpDelete: the details class folder", _wpDelete( dir, 0 ) == OK_DELETE && !exists( "WPSDCLS" ) );
}

/* One saved value of a WPFolder state record (wpobject.c's format):
 * class "WPFolder", key, kind (1 a string, 2 a long), the data. */
static unsigned char *put_saved( unsigned char *p, ULONG key, ULONG kind, const void *data, ULONG len )
{
    ULONG w[3];
    w[0] = 8;
    memcpy( p, w, 4 );
    memcpy( p + 4, "WPFolder", 8 );
    w[0] = key;
    w[1] = kind;
    w[2] = len;
    memcpy( p + 12, w, 12 );
    memcpy( p + 24, data, len );
    return( p + 24 + len );
}

/* A folder awakened from a state EA naming sort class `cls` (key 12),
 * the icon views' field 0 (key 1) and the details view's `details` (key
 * 11); NULL when it cannot be made. */
static WPFolder *folder_with_sort( const char *name, const char *cls, ULONG details )
{
    unsigned char rec[256], *p = rec;
    ULONG         w[3] = { 0x4F505757UL, 1, 8 }, count = 3, zero = 0;
    char          full[CCHMAXPATH];
    memcpy( p, w, 12 );
    memcpy( p + 12, "WPFolder", 8 );
    memcpy( p + 20, &count, 4 );
    p = put_saved( p + 24, 12, 1, cls, (ULONG)strlen( cls ) + 1 );
    p = put_saved( p, 1, 2, &zero, 4 );
    p = put_saved( p, 11, 2, &details, 4 );
    DosCreateDir( (PSZ)name, NULL );
    DosQueryPathInfo( (PSZ)name, FIL_QUERYFULLNAME, full, sizeof( full ) );
    wrp_wps_write_ea( full, "WARPINE.WPSTATE", rec, (ULONG)( p - rec ) );
    return( _wpclsQueryFolder( _WPObject, full, FALSE ) );
}

/* A sort for each view and the sort class (round seven S6): the details
 * view sorted on its own, a field's pfnSort, objects not of the class
 * last, the class and the details view's field kept with the state. */
static void view_sort_checks( void )
{
    char          full[CCHMAXPATH], order[128];
    WPFolder     *dir, *again;
    WPObject     *alpha, *beta;
    HWND          icons, details;
    PSORTFASTINFO info;
    SORTFASTINFO  copy;
    ULONG         by_size, by_text = 0, text = 0;
    int           sorts;
    DosCreateDir( "WPSVSORT", NULL );
    make_file( "WPSVSORT\\a.txt", "the longest of the two files" );
    make_file( "WPSVSORT\\b.txt", "short" );
    DosQueryPathInfo( "WPSVSORT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "view sorts: a folder", FALSE ); return; }
    /* Two notes among the files, listed before the views open (which
     * list the folder's content as they fill). */
    alpha = (WPObject *)_wpclsNew( _Note, "Alpha", "TEXT=apple", dir, FALSE );
    beta = (WPObject *)_wpclsNew( _Note, "Beta", "TEXT=pear", dir, FALSE );
    if( alpha ) _wpAddToContent( dir, alpha );
    if( beta ) _wpAddToContent( dir, beta );
    icons = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    details = _wpOpen( dir, NULLHANDLE, OPEN_DETAILS, 0 );
    sort_field( dir, "Size", &by_size );
    copy.pfnCompare = NULL;
    copy.FieldOffset = by_size;
    copy.Class = _WPFileSystem;
    check( "wpSetFldrSort: OPEN_DETAILS by size (the notes, not files, last), the icon view by title still",
           icons && details && _wpSetFldrSort( dir, &copy, OPEN_DETAILS, 0 )
           && strcmp( first_record( details ), "b.txt" ) == 0 && strcmp( first_record( icons ), "a.txt" ) == 0 );
    info = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_DETAILS, 0 );
    check( "wpQueryFldrSort: each view's own field",
           info && info->FieldOffset == by_size
           && ( info = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_CONTENTS, 0 ) ) != NULL && info->FieldOffset != by_size );
    check( "wpSetFldrSort: a view of neither kind refused", !_wpSetFldrSort( dir, &copy, OPEN_TREE, 0 ) );
    check( "wpSetFldrSort: NULL, the details view by title again",
           _wpSetFldrSort( dir, NULL, OPEN_DETAILS, 0 ) && strcmp( first_record( details ), "a.txt" ) == 0 );
    check( "wpQueryFldrSortClass: WPFileSystem at first", _wpQueryFldrSortClass( dir ) == _WPFileSystem );
    check( "wpSetFldrSortClass: not a Workplace class refused",
           !_wpSetFldrSortClass( dir, NULL ) && !_wpSetFldrSortClass( dir, (M_WPObject *)_somGetClass( SOMClassMgrObject ) )
           && _wpQueryFldrSortClass( dir ) == _WPFileSystem );
    check( "wpSetFldrSortClass: Note, its Text field to sort by",
           alpha && beta && _wpSetFldrSortClass( dir, (M_WPObject *)_Note ) && _wpQueryFldrSortClass( dir ) == (M_WPObject *)_Note
           && ( text = sort_field( dir, "Text", &by_text ) ) < wrp_wps_sort_fields( dir, NULL, NULL, 16 )
           && sort_field( dir, "Size", NULL ) == wrp_wps_sort_fields( dir, NULL, NULL, 16 ) );
    copy.FieldOffset = by_text;
    copy.Class = (M_WPObject *)_Note;
    sorts = note_sorts;
    _wpSetFldrSort( dir, &copy, OPEN_DETAILS, 0 );
    record_order( details, order, sizeof( order ) );
    check( "the details view by Note's Text: its sort function, Z first, the files last",
           note_sorts > sorts && strcmp( order, "Beta,Alpha,a.txt,b.txt" ) == 0 );
    record_order( icons, order, sizeof( order ) );
    check( "the icon view by title still", strcmp( order, "a.txt,Alpha,b.txt,Beta" ) == 0 );
    info = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_DETAILS, 0 );
    check( "wpQueryFldrSort: the sort class", info && info->Class == (M_WPObject *)_Note && info->FieldOffset == by_text );
    check( "wpSetFldrSortClass: back to WPFileSystem, a field it has not: by title",
           _wpSetFldrSortClass( dir, (M_WPObject *)_WPFileSystem )
           && ( info = (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_DETAILS, 0 ) ) != NULL
           && info->FieldOffset == ( (PSORTFASTINFO)_wpQueryFldrSort( dir, OPEN_CONTENTS, 0 ) )->FieldOffset );
    if( alpha ) { _wpDeleteFromContent( dir, alpha ); _wpFree( alpha ); }
    if( beta ) { _wpDeleteFromContent( dir, beta ); _wpFree( beta ); }
    _wpClose( dir );
    check( "wpDelete: the view sort folder", _wpDelete( dir, 0 ) == OK_DELETE && !exists( "WPSVSORT" ) );
    again = folder_with_sort( "WPSVSRT2", "Note", text );
    info = again ? (PSORTFASTINFO)_wpQueryFldrSort( again, OPEN_DETAILS, 0 ) : NULL;
    check( "wpRestoreState: the sort class by name and the details view's field",
           again && _wpQueryFldrSortClass( again ) == (M_WPObject *)_Note && info && info->FieldOffset == by_text );
    if( again ) _wpDelete( again, 0 );
    again = folder_with_sort( "WPSVSRT3", "NoSuchClass", 99 );
    info = again ? (PSORTFASTINFO)_wpQueryFldrSort( again, OPEN_DETAILS, 0 ) : NULL;
    check( "wpRestoreState: an unknown class and a field out of range, WPFileSystem by title",
           again && _wpQueryFldrSortClass( again ) == _WPFileSystem && info
           && info->FieldOffset == ( (PSORTFASTINFO)_wpQueryFldrSort( again, OPEN_CONTENTS, 0 ) )->FieldOffset );
    if( again ) _wpDelete( again, 0 );
}

/* A 4 x 4 .BMP of 24 bits a pel, every pel `rgb` (0xRRGGBB). */
/* A 4 x 4 PNG of 0x2040C0 (ADR-0208). */
static const unsigned char blue_png[] = {
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x04,
    0x00, 0x00, 0x00, 0x04, 0x08, 0x02, 0x00, 0x00, 0x00, 0x26, 0x93, 0x09, 0x29, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41,
    0x54, 0x78, 0xDA, 0x63, 0x50, 0x70, 0x38, 0x00, 0x47, 0x0C, 0xC4, 0x71, 0x00, 0xCA, 0x43, 0x12, 0x01, 0x3F, 0x2F, 0xBA,
    0x46, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82 };

static void make_png( const char *name )
{
    HFILE f;
    ULONG action, wrote;
    if( DosOpen( (PSZ)name, &f, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL ) != NO_ERROR ) return;
    DosWrite( f, (PVOID)blue_png, sizeof( blue_png ), &wrote );
    DosClose( f );
}

/* Whether a view's container holds a picture of its own (ADR-0208). */
static BOOL has_wallpaper( HWND cnr )
{
    WRPBACKGROUND bg;
    return( cnr && WinQueryPresParam( cnr, WRP_PP_BACKGROUNDIMAGE, 0, NULL, sizeof( bg ), &bg, QPF_NOINHERIT ) > 2 * sizeof( ULONG ) );
}

static BOOL make_bmp( const char *name, ULONG rgb )
{
    unsigned char b[14 + 40 + 4 * 12];
    HFILE         hf;
    ULONG         action, written, i;
    memset( b, 0, sizeof( b ) );
    b[0] = 'B'; b[1] = 'M';
    b[2] = sizeof( b );
    b[10] = 54;
    b[14] = 40;
    b[18] = 4;
    b[22] = 4;
    b[26] = 1;
    b[28] = 24;
    for( i = 54; i + 2 < sizeof( b ); i += 3 ) {
        b[i] = (unsigned char)rgb;
        b[i + 1] = (unsigned char)( rgb >> 8 );
        b[i + 2] = (unsigned char)( rgb >> 16 );
    }
    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR )
        return( FALSE );
    DosWrite( hf, b, sizeof( b ), &written );
    DosClose( hf );
    return( written == sizeof( b ) );
}

/* A 4 x 4 run-length encoded .BMP (Windows' 40-byte header): `bits` 8
 * (BCA_RLE8) or 4 (BCA_RLE4), every pel colour index 1, whose colour is
 * `rgb`; `image` the cbImage written (the stream is 18 bytes); `used`
 * the colour table's cclrUsed (0: a whole table). */
static BOOL make_rle_bmp( const char *name, ULONG bits, ULONG rgb, ULONG image, ULONG used )
{
    unsigned char b[14 + 40 + 256 * 4 + 18];
    ULONG         colors = used ? used : 1UL << bits, off = 14 + 40 + colors * 4, size = off + 18, i, action, written;
    HFILE         hf;
    memset( b, 0, sizeof( b ) );
    b[0] = 'B'; b[1] = 'M';
    memcpy( b + 2, &size, 4 );
    memcpy( b + 10, &off, 4 );
    b[14] = 40;
    b[18] = 4;
    b[22] = 4;
    b[26] = 1;
    b[28] = (unsigned char)bits;
    b[30] = bits == 8 ? 1 : 2;              /* BCA_RLE8 / BCA_RLE4 */
    memcpy( b + 34, &image, 4 );
    memcpy( b + 46, &used, 4 );
    b[14 + 40 + 4] = (unsigned char)rgb;    /* index 1: blue, green, red */
    b[14 + 40 + 5] = (unsigned char)( rgb >> 8 );
    b[14 + 40 + 6] = (unsigned char)( rgb >> 16 );
    for( i = 0; i < 4; i++ ) {               /* a run of 4 pels, end of line */
        b[off + 4 * i] = 4;
        b[off + 4 * i + 1] = bits == 8 ? 1 : 0x11;
    }
    b[off + 17] = 1;                         /* 0 1: end of bitmap */
    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR )
        return( FALSE );
    DosWrite( hf, b, size, &written );
    DosClose( hf );
    return( written == size );
}

static ULONG cnr_attr( HWND cnr )
{
    CNRINFO ci;
    memset( &ci, 0, sizeof( ci ) );
    WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMSHORT( sizeof( ci ) ) );
    return( ci.flWindowAttr );
}

static ULONG cnr_records( HWND cnr )
{
    CNRINFO ci;
    memset( &ci, 0, sizeof( ci ) );
    WinSendMsg( cnr, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMSHORT( sizeof( ci ) ) );
    return( ci.cRecords );
}

/* The pel at (x, y) of window `hwnd`, as 0xRRGGBB. */
static LONG pel_at( HWND hwnd, LONG x, LONG y )
{
    HPS    hps = WinGetPS( hwnd );
    POINTL p;
    LONG   c;
    p.x = x;
    p.y = y;
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    c = GpiQueryPel( hps, &p );
    WinReleasePS( hps );
    return( c );
}

/* libwps: a folder's include filters (wpsint.h). */
void wrp_wps_folder_include( void *folder, char *out, ULONG cb );

/* One saved value of a state record: class "WPFolder", `key`, a long. */
static unsigned char *put_saved_long( unsigned char *p, ULONG key, ULONG value )
{
    ULONG w[3];
    w[0] = 8;
    memcpy( p, w, 4 );
    memcpy( p + 4, "WPFolder", 8 );
    w[0] = key;
    w[1] = 2;        /* a long (wpobject.c's SAVED_LONG) */
    w[2] = 4;
    memcpy( p + 12, w, 12 );
    memcpy( p + 24, &value, 4 );
    return( p + 28 );
}

/* A folder awakened from a state EA whose look is out of range (another
 * program may write it): those values left at their defaults, the valid
 * include filter taken. */
static void junk_look_checks( void )
{
    unsigned char rec[12 + 8 + 4 + 4 * 28 + 4 + 8 + 12 + 6], *p = rec;
    ULONG         w[3] = { 0x4F505757UL, 1, 8 }, count = 5, n;
    char          full[CCHMAXPATH], inc[64];
    WPFolder     *dir;
    PSZ           image = NULL;
    ULONG         mode = 9, scale = 0, type = 9;
    LONG          color = 0;
    memcpy( p, w, 12 );
    memcpy( p + 12, "WPFolder", 8 );
    memcpy( p + 20, &count, 4 );
    p = put_saved_long( p + 24, 4, CV_ICON | CV_NAME );
    p = put_saved_long( p, 7, 77 );
    p = put_saved_long( p, 8, 0 );
    p = put_saved_long( p, 10, 0x7F000000 );
    n = 8;
    memcpy( p, &n, 4 );
    memcpy( p + 4, "WPFolder", 8 );
    w[0] = 5; w[1] = 1; w[2] = 6;      /* key 5, a string (SAVED_STRING), 6 bytes */
    memcpy( p + 12, w, 12 );
    memcpy( p + 24, "*.TXT", 6 );
    DosCreateDir( "WPSJUNKF", NULL );
    DosQueryPathInfo( "WPSJUNKF", FIL_QUERYFULLNAME, full, sizeof( full ) );
    wrp_wps_write_ea( full, "WARPINE.WPSTATE", rec, sizeof( rec ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "look: a folder with junk in its state", FALSE ); DosDeleteDir( "WPSJUNKF" ); return; }
    inc[0] = '\0';
    wrp_wps_folder_include( dir, inc, sizeof( inc ) );
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "a folder's look out of range in its state EA: the defaults, the valid filter taken",
           _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == CV_ICON && mode == BACKGROUND_NORMAL_IMAGE && scale == 1
           && color == USE_GLOBAL_COLOR && type == BACKGROUND_COLOR_ONLY && strcmp( inc, "*.TXT" ) == 0 );
    _wpDelete( dir, 0 );
}

/* A folder's look (round seven S5): the View page and ICONVIEW=
 * (wpSetFldrAttr / wpQueryFldrAttr), the Include page's name filters, the
 * Background page and BACKGROUND= (wpSetFldrBackground /
 * wpQueryFldrBackground), a tiled .BMP drawn behind the icon view, all
 * kept in the folder's WARPINE.WPSTATE EA, junk there refused. */
void  wrp_wps_folder_font( void *folder, ULONG ulView, char *out, ULONG cb );
ULONG wrp_wps_folder_icon_format( void *folder );
void  wrp_wps_default_folder_background( void *folder );

/* libwps: the desktop's archives (wpsint.h, round eight S7). */
void  wrp_wps_archive_settings( BOOL *create, BOOL *recovery, ULONG *timeout );
ULONG wrp_wps_archive_now( void );
ULONG wrp_wps_archive_list( char when[3][32] );
ULONG wrp_wps_restore_archive( ULONG n );

/* Round eight S7: the Desktop's Archive page (wpAddDesktopArcRest1Page)
 * sets what WPSHELL /DESKTOP does at its start, kept in the user profile;
 * archives made keep three, the newest first, and one put back restores
 * the profile it holds. */
static void set_read_only( const char *file, BOOL on )
{
    FILESTATUS3 st;
    if( DosQueryPathInfo( file, FIL_STANDARD, &st, sizeof( st ) ) != NO_ERROR ) return;
    st.attrFile = on ? st.attrFile | FILE_READONLY : st.attrFile & ~FILE_READONLY;
    DosSetPathInfo( file, FIL_STANDARD, &st, sizeof( st ), 0 );
}

/* Archives that fail cost none of the others, an unfinished one is not put
 * back, and a read-only CONFIG.SYS is archived, dropped and put back (code
 * review 2026-12-17). */
static void archive_failure_checks( void )
{
    char  when[3][32], before[32];
    ULONG i, n;
    BOOL  made = !exists( "C:\\CONFIG.SYS" );
    wrp_wps_archive_list( when );
    strcpy( before, when[0] );
    /* A file where the new archive's folder goes: it cannot be made. */
    make_file( "C:\\OS2\\ARCHIVES\\NEW", "in the way" );
    check( "an archive that cannot be made: an error, the three others kept",
           wrp_wps_archive_now() != NO_ERROR && wrp_wps_archive_list( when ) == 3 && strcmp( when[0], before ) == 0
           && strncmp( when[2], "20", 2 ) == 0 );
    DosDelete( "C:\\OS2\\ARCHIVES\\NEW" );
    if( made ) make_file( "C:\\CONFIG.SYS", "REM archived\r\n" );
    set_read_only( "C:\\CONFIG.SYS", TRUE );
    for( i = 0, n = 0; i < 5; i++ ) n += wrp_wps_archive_now() == NO_ERROR;
    check( "a read-only CONFIG.SYS: five archives made, the old ones dropped",
           n == 5 && wrp_wps_archive_list( when ) == 3 && exists( "C:\\OS2\\ARCHIVES\\3\\CONFIG.SYS" ) );
    check( "... and put back over the read-only one",
           wrp_wps_restore_archive( 2 ) == NO_ERROR && exists( "C:\\CONFIG.SYS" ) && !exists( "C:\\CONFIG.SYS.NEW" ) );
    /* A later Warpine's profile (ADR-0252): no program would start with it. */
    DosDelete( "C:\\OS2\\ARCHIVES\\3\\OS2.INI" );
    make_file( "C:\\OS2\\ARCHIVES\\3\\OS2.INI", "; warpine-profile 9\n" );
    n = wrp_wps_restore_archive( 3 );
    PrfWriteProfileString( HINI_USERPROFILE, "WpsObjectTest", "AfterRestore", "there" );
    check( "an archive with a later Warpine's profile: not put back",
           n == ERROR_BAD_FORMAT && !exists( "C:\\OS2\\OS2.INI.NEW" )
           && PrfQueryProfileSize( HINI_USERPROFILE, "WpsObjectTest", "AfterRestore", &n ) && n == 6 );
    PrfWriteProfileData( HINI_USERPROFILE, "WpsObjectTest", NULL, NULL, 0 );
    DosDelete( "C:\\OS2\\ARCHIVES\\1\\WHEN" );
    check( "an archive without its time, never finished: not put back",
           wrp_wps_restore_archive( 1 ) == ERROR_FILE_NOT_FOUND );
    set_read_only( "C:\\CONFIG.SYS", FALSE );
    if( made ) DosDelete( "C:\\CONFIG.SYS" );
}

static void archive_checks( HAB hab )
{
    WPFolder *desk = _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
    HWND      frame = desk ? _wpOpen( desk, NULLHANDLE, OPEN_SETTINGS, 0 ) : NULLHANDLE;
    HWND      nb = frame ? notebook_of( frame ) : NULLHANDLE, page = NULLHANDLE;
    BOOL      create = TRUE, recovery = TRUE;
    ULONG     timeout = 0, i, n;
    char      when[3][32], got[16] = "";
    for( i = 0; nb && i < pages( nb ) && !page; i++ ) {
        HWND w = page_window( nb, i );
        if( w && WinWindowFromID( w, 1300 ) ) {
            page = w;
            /* On top, where the notebook's buttons go. */
            WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, i ) ), 0 );
            pump( hab );
        }
    }
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    check( "archive settings: none made, no recovery choices, a 10-second wait", !create && !recovery && timeout == 10 );
    check( "the Desktop's Settings: an Archive page", page && !checked( page, 1300 ) && !checked( page, 1301 ) );
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1300, BN_CLICKED ), 0 );
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1301, BN_CLICKED ), 0 );
        type_text( hab, page, 1302, "25" );
        pump( hab );
        WinQueryDlgItemText( page, 1302, sizeof( got ), got );
    }
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    check( "... its choices clicked and its wait typed, in the profile",
           create && recovery && timeout == 25 && page && checked( page, 1300 ) && checked( page, 1301 ) && strcmp( got, "25" ) == 0 );
    if( page ) type_text( hab, page, 1302, "9999" );
    wrp_wps_archive_settings( NULL, NULL, &timeout );
    check( "... a wait past 600 s not taken", timeout == 25 );
    if( nb ) press( hab, nb, WPSETTINGS_DEFAULT );
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    check( "... Default: none, no choices, 10 s", !create && !recovery && timeout == 10 && page && !checked( page, 1300 ) );
    if( nb ) press( hab, nb, WPSETTINGS_UNDO );
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    check( "... Undo: as the page found them", !create && !recovery && timeout == 10 );
    if( frame ) WinDestroyWindow( frame );
    /* Four archives made: three kept, the newest first. */
    PrfWriteProfileString( HINI_USERPROFILE, "WrpTest:Archive", "Mark", "archived" );
    for( i = 0, n = 0; i < 4; i++ ) n += wrp_wps_archive_now() == NO_ERROR;
    check( "wrp_wps_archive_now four times: three archives, each with its time",
           n == 4 && wrp_wps_archive_list( when ) == 3 && strncmp( when[0], "20", 2 ) == 0 && strncmp( when[2], "20", 2 ) == 0 );
    PrfWriteProfileString( HINI_USERPROFILE, "WrpTest:Archive", "Mark", "changed" );
    got[0] = '\0';
    check( "an archive put back: the profile it holds",
           wrp_wps_restore_archive( 1 ) == NO_ERROR
           && PrfQueryProfileString( HINI_USERPROFILE, "WrpTest:Archive", "Mark", "", got, sizeof( got ) ) && strcmp( got, "archived" ) == 0 );
    check( "... none but 1 to 3", wrp_wps_restore_archive( 0 ) == ERROR_INVALID_PARAMETER
                                  && wrp_wps_restore_archive( 4 ) == ERROR_INVALID_PARAMETER );
    PrfWriteProfileString( HINI_USERPROFILE, "WrpTest:Archive", NULL, NULL );
    archive_failure_checks();
}

/* libwps: the folder menu bar (wpsint.h, round eight S9). */
BOOL  wrp_wps_folder_menu_bars( void );
ULONG wrp_wps_folder_menu_bar_setting( void *folder );

/* Round eight S9: a folder's menu bar follows the system-wide setting
 * unless it has its own (MENUBAR_DEFAULT), set on its Menu page
 * (wpAddFolderMenu2Page), and its views follow. */
static void folder_menu_checks( HAB hab )
{
    WPFolder *dir;
    HWND      frame, nb, page = NULLHANDLE, view;
    ULONG     i;
    DosCreateDir( "WPSMENU", NULL );
    dir = _wpclsQueryFolder( _WPObject, "WPSMENU", FALSE );
    if( !dir ) { check( "folder menu: a folder", FALSE ); return; }
    check( "a new folder: the system's setting, no menu bar",
           wrp_wps_folder_menu_bar_setting( dir ) == MENUBAR_DEFAULT && !wrp_wps_folder_menu_bars()
           && _wpQueryMenuBarVisibility( dir ) == MENUBAR_OFF );
    frame = _wpOpen( dir, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    for( i = 0; nb && i < pages( nb ) && !page; i++ ) {
        HWND w = page_window( nb, i );
        if( w && WinWindowFromID( w, 1403 ) ) {
            page = w;
            WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, i ) ), 0 );
            pump( hab );
        }
    }
    check( "its Menu page: as all folders, which show none", page && checked( page, 1400 ) && !checked( page, 1403 ) );
    if( page ) WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1403, BN_CLICKED ), 0 );
    check( "... every folder's menu bar shown: this one's too",
           wrp_wps_folder_menu_bars() && _wpQueryMenuBarVisibility( dir ) == MENUBAR_ON && page && checked( page, 1403 ) );
    view = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    check( "... its view has one", view && WinWindowFromID( view, FID_MENU ) );
    if( view ) WinDestroyWindow( view );
    if( page ) WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1402, BN_CLICKED ), 0 );
    view = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    check( "... Do not display: its own, the system's ignored",
           _wpQueryMenuBarVisibility( dir ) == MENUBAR_OFF && wrp_wps_folder_menu_bar_setting( dir ) == MENUBAR_OFF
           && view && !WinWindowFromID( view, FID_MENU ) && page && checked( page, 1402 ) && !checked( page, 1400 ) );
    if( view ) WinDestroyWindow( view );
    if( nb ) press( hab, nb, WPSETTINGS_UNDO );
    check( "... Undo: as the page found them",
           wrp_wps_folder_menu_bar_setting( dir ) == MENUBAR_DEFAULT && !wrp_wps_folder_menu_bars() );
    _wpSetup( dir, "MENUBAR=YES" );
    check( "MENUBAR=YES: its own", wrp_wps_folder_menu_bar_setting( dir ) == MENUBAR_ON );
    if( nb ) press( hab, nb, WPSETTINGS_DEFAULT );
    check( "... Default: as all folders again", wrp_wps_folder_menu_bar_setting( dir ) == MENUBAR_DEFAULT
                                                && page && checked( page, 1400 ) );
    if( frame ) WinDestroyWindow( frame );
    pump( hab );
}

/* The first object titled `title` in `folder`'s content, or NULL. */
static WPObject *content_titled( WPFolder *folder, const char *title )
{
    WPObject *o;
    for( o = _wpQueryContent( folder, NULL, QC_FIRST ); o; o = _wpQueryContent( folder, o, QC_NEXT ) )
        if( strcmp( _wpQueryTitle( o ), title ) == 0 ) return( o );
    return( NULL );
}

/* Round eight S8: an abstract object dragged from another process (no
 * source window of this one) is found by the handle its item names, and
 * awakened from the user profile; copied or shadowed, never moved. */
static void foreign_drag_checks( HAB hab )
{
    WPFolder *a, *b;
    WPObject *prog;
    PDRAGINFO pdi;
    DRAGITEM  it;
    char      name[64] = "";
    HWND      view;
    DosCreateDir( "WPSXDRAG", NULL );
    DosCreateDir( "WPSXDRAG\\A", NULL );
    DosCreateDir( "WPSXDRAG\\B", NULL );
    a = _wpclsQueryFolder( _WPObject, "WPSXDRAG\\A", FALSE );
    b = _wpclsQueryFolder( _WPObject, "WPSXDRAG\\B", FALSE );
    prog = a ? (WPObject *)_wpclsNew( _WPProgram, "Far program", "EXENAME=C:\\FAR.EXE", a, FALSE ) : NULL;
    pdi = DrgAllocDraginfo( 1 );
    if( !a || !b || !prog || !pdi ) { check( "foreign drag: folders, a program object", FALSE ); return; }
    memset( &it, 0, sizeof( it ) );
    _wpFormatDragItem( prog, &it );
    DrgQueryStrName( it.hstrContainerName, sizeof( name ), name );
    check( "an abstract object's item names its handle", strncmp( name, "WRPHOBJECT:", 11 ) == 0
                                                          && strtoul( name + 11, NULL, 16 ) == _wpQueryHandle( prog ) );
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    pdi->hwndSource = NULLHANDLE;
    pdi->usOperation = DO_MOVE;
    check( "from another process: not moved", SHORT1FROMMR( _wpDragOver( (WPObject *)b, NULLHANDLE, pdi ) ) == DOR_NODROPOP
                                              && (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ERROR
                                              && _wpQueryFolder( prog ) == a );
    pdi->usOperation = DO_COPY;
    check( "... copied, by its handle", SHORT1FROMMR( _wpDragOver( (WPObject *)b, NULLHANDLE, pdi ) ) == DOR_DROP
                                        && (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE
                                        && content_titled( b, "Far program" ) && _wpQueryFolder( prog ) == a );
    pdi->usOperation = DO_LINK;
    check( "... shadowed", (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE );
    {
        /* The Trash Bin takes no other process's object either. */
        WPObject *bin = (WPObject *)_wpclsQueryFolder( _WPObject, "<WP_TRASH>", FALSE );
        pdi->usOperation = DO_MOVE;
        check( "... nor put in the Trash Bin", bin && SHORT1FROMMR( _wpDragOver( bin, NULLHANDLE, pdi ) ) == DOR_NODROP
                                              && (LONG)LONGFROMMR( _wpDrop( bin, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ERROR
                                              && _wpQueryFolder( prog ) == a );
    }
    /* From this process (a window of its own): moved, as before. */
    view = _wpViewObject( (WPObject *)a, NULLHANDLE, OPEN_CONTENTS, 0 );
    pdi->hwndSource = view;
    pdi->usOperation = DO_MOVE;
    check( "from this process: moved", view && SHORT1FROMMR( _wpDragOver( (WPObject *)b, NULLHANDLE, pdi ) ) == DOR_DROP
                                       && (LONG)LONGFROMMR( _wpDrop( (WPObject *)b, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE
                                       && _wpQueryFolder( prog ) == b );
    DrgDeleteDraginfoStrHandles( pdi );
    /* A handle that names nothing. */
    memset( &it, 0, sizeof( it ) );
    it.hstrRMF = DrgAddStrHandle( "<DRM_OBJECT,DRF_OBJECT>" );
    it.hstrContainerName = DrgAddStrHandle( "WRPHOBJECT:0002FFFF" );
    it.ulItemID = 1;
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    pdi->hwndSource = NULLHANDLE;
    pdi->usOperation = DO_COPY;
    check( "... an item naming no object's handle refused", SHORT1FROMMR( _wpDragOver( (WPObject *)b, NULLHANDLE, pdi ) ) == DOR_NEVERDROP );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
    if( view ) _wpClose( (WPObject *)a );
    pump( hab );
}

/* A view's container: the client's child 1. */
static HWND view_container( HWND view )
{
    return( view ? WinWindowFromID( WinWindowFromID( view, FID_CLIENT ), 1 ) : NULLHANDLE );
}

/* The pel near container `cnr`'s bottom right, where no record lies,
 * after it painted. */
static LONG corner_pel( HAB hab, HWND cnr )
{
    RECTL r;
    if( !cnr ) return( -1 );
    WinInvalidateRect( cnr, NULL, TRUE );
    WinUpdateWindow( cnr );
    pump( hab );
    WinQueryWindowRect( cnr, &r );
    return( pel_at( cnr, r.xRight - 3, 2 ) );
}

/* Round eight S5: run-length encoded backgrounds (RLE8, RLE4), one whose
 * cbImage runs past its file refused, and the background in the tree and
 * details views too. */
static void background_rle_checks( HAB hab )
{
    char      full[CCHMAXPATH], setup[CCHMAXPATH + 64];
    WPFolder *dir;
    HWND      icons, tree, details;
    DosCreateDir( "WPSRLE", NULL );
    make_file( "WPSRLE\\a.txt", "a" );
    make_rle_bmp( "WPSRLE\\rle8.bmp", 8, 0x00FF00, 18, 0 );
    make_rle_bmp( "WPSRLE\\rle4.bmp", 4, 0x0000FF, 18, 0 );
    make_rle_bmp( "WPSRLE\\long.bmp", 8, 0xFF00FF, 4096, 0 );
    make_rle_bmp( "WPSRLE\\short.bmp", 8, 0xFFFF00, 18, 2 );
    DosQueryPathInfo( "WPSRLE", FIL_QUERYFULLNAME, full, sizeof( full ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "RLE backgrounds: a folder", FALSE ); return; }
    snprintf( setup, sizeof( setup ), "BACKGROUND=%s\\rle8.bmp,T,1,I,0 128 128", full );
    _wpSetup( dir, setup );
    icons = view_container( _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 ) );
    tree = view_container( _wpOpen( dir, NULLHANDLE, OPEN_TREE, 0 ) );
    details = view_container( _wpOpen( dir, NULLHANDLE, OPEN_DETAILS, 0 ) );
    check( "an RLE8 background tiled behind the icon view", corner_pel( hab, icons ) == 0x00FF00 );
    check( "... and behind the tree and details views (WRP_PP_BACKGROUNDIMAGE on their containers, ADR-0208)",
           tree && details && has_wallpaper( tree ) && has_wallpaper( details ) && !( cnr_attr( tree ) & CA_OWNERPAINTBACKGROUND )
           && corner_pel( hab, tree ) == 0x00FF00 && corner_pel( hab, details ) == 0x00FF00 );
    check( "... wpQueryFldrAttr's tree and details attributes without it",
           !( _wpQueryFldrAttr( dir, OPEN_TREE ) & CA_OWNERPAINTBACKGROUND )
           && !( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CA_OWNERPAINTBACKGROUND ) );
    snprintf( setup, sizeof( setup ), "BACKGROUND=%s\\rle4.bmp,T,1,I,0 128 128", full );
    _wpSetup( dir, setup );
    check( "an RLE4 background, the open views following", corner_pel( hab, tree ) == 0x0000FF && corner_pel( hab, icons ) == 0x0000FF );
    snprintf( setup, sizeof( setup ), "BACKGROUND=%s\\long.bmp,T,1,I,0 128 128", full );
    _wpSetup( dir, setup );
    /* Warpine reads the stream to its end of bitmap, whatever cbImage
     * says, within the file (ADR-0208: bitmap_codec). */
    check( "an RLE stream said to run past its file: read within the file", corner_pel( hab, details ) == 0xFF00FF );
    snprintf( setup, sizeof( setup ), "BACKGROUND=%s\\short.bmp,T,1,I,0 128 128", full );
    _wpSetup( dir, setup );
    check( "a colour table shorter than 2^bits (cclrUsed) taken", corner_pel( hab, details ) == 0xFFFF00 );
    _wpSetup( dir, "BACKGROUND=(none),,,C,0 128 128" );
    check( "no image: the tree view's container holds none",
           tree && !has_wallpaper( tree ) && corner_pel( hab, tree ) == 0x008080 );
    /* ADR-0208: a PNG, filling the view (Warpine's own mode). */
    make_png( "WPSRLE\\blue.png" );
    snprintf( setup, sizeof( setup ), "BACKGROUND=%s\\blue.png,F,1,I,0 128 128", full );
    _wpSetup( dir, setup );
    {
        PSZ   image = NULL;
        ULONG mode = 0, scale = 0, type = 0;
        LONG  color = 0;
        _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
        check( "a PNG background filling the view (BACKGROUND=...,F)",
               mode == WRP_BACKGROUND_FILLED_IMAGE && type == BACKGROUND_IMAGE && corner_pel( hab, icons ) == 0x2040C0
               && corner_pel( hab, details ) == 0x2040C0 );
    }
    _wpClose( dir );
}

/* ADR-0208: the desktop, its background never set, shows
 * C:\WARPINE\WALLPAPERS\wallpaper-07.png filling it; one set keeps its
 * choice, and the page's Default gives the picture back. */
static void desktop_wallpaper_checks( void )
{
    WPFolder *desk = _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
    PSZ       image = NULL;
    ULONG     mode = 0, scale = 0, type = 0;
    LONG      color = 0;
    if( !desk ) { check( "the desktop's wallpaper: the desktop", FALSE ); return; }
    _wpQueryFldrBackground( desk, &image, &mode, &scale, &type, &color );
    check( "the desktop's default background: wallpaper-07.png filling it",
           image && stricmp( image, "C:\\WARPINE\\WALLPAPERS\\wallpaper-07.png" ) == 0 && mode == WRP_BACKGROUND_FILLED_IMAGE
           && type == BACKGROUND_IMAGE && color == USE_GLOBAL_COLOR );
    _wpSetFldrBackground( desk, NULL, BACKGROUND_NORMAL_IMAGE, 1, BACKGROUND_COLOR_ONLY, USE_GLOBAL_COLOR );
    _wpQueryFldrBackground( desk, &image, &mode, &scale, &type, &color );
    check( "... the colour alone once chosen", image == NULL && type == BACKGROUND_COLOR_ONLY );
    wrp_wps_default_folder_background( desk );
    _wpQueryFldrBackground( desk, &image, &mode, &scale, &type, &color );
    check( "... and the picture again by Default", image && type == BACKGROUND_IMAGE && mode == WRP_BACKGROUND_FILLED_IMAGE );
}

static void folder_look_checks( HAB hab )
{
    char           full[CCHMAXPATH], bmp[CCHMAXPATH];
    WPFolder      *dir;
    HWND           view, frame, nb, page, cnr;
    PSZ            image = NULL;
    ULONG          mode = 9, scale = 0, type = 9, cb = 0, got, n;
    LONG           color = 0;
    RECTL          r;
    unsigned char *ea;
    DosCreateDir( "WPSLOOK", NULL );
    make_file( "WPSLOOK\\a.txt", "a" );
    make_file( "WPSLOOK\\b.doc", "b" );
    make_file( "WPSLOOK\\c.txt", "c" );
    make_bmp( "WPSLOOK\\back.bmp", 0xFF0000 );
    DosQueryPathInfo( "WPSLOOK", FIL_QUERYFULLNAME, full, sizeof( full ) );
    DosQueryPathInfo( "WPSLOOK\\back.bmp", FIL_QUERYFULLNAME, bmp, sizeof( bmp ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "look: a folder", FALSE ); return; }
    check( "wpQueryFldrAttr: a non-grid icon view of normal icons, the tree and details views' own",
           _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == CV_ICON && ( _wpQueryFldrAttr( dir, OPEN_TREE ) & CV_TREE )
           && ( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CV_DETAIL ) );
    check( "wpSetFldrAttr: the details view's refused, and a mixed format",
           !_wpSetFldrAttr( dir, CV_TEXT, OPEN_DETAILS ) && !_wpSetFldrAttr( dir, CV_ICON | CV_NAME, OPEN_CONTENTS ) );
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "wpQueryFldrBackground: the system's colour, no image",
           image == NULL && type == BACKGROUND_COLOR_ONLY && color == USE_GLOBAL_COLOR && scale == 1 );
    view = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    cnr = view ? WinWindowFromID( WinWindowFromID( view, FID_CLIENT ), 1 ) : NULLHANDLE;
    frame = _wpOpen( dir, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    /* View: flowed, small icons. */
    page = nb ? page_window( nb, 0 ) : NULLHANDLE;
    check( "View page: non-grid and normal size checked", page && checked( page, 1000 ) && checked( page, 1003 ) );
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1001, BN_CLICKED ), 0 );
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1004, BN_CLICKED ), 0 );
        pump( hab );
    }
    check( "View page: flowed with small icons, the open icon view too",
           page && _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == ( CV_NAME | CV_FLOW | CV_MINI )
           && ( cnr_attr( cnr ) & ( CV_NAME | CV_FLOW | CV_MINI | CV_ICON ) ) == ( CV_NAME | CV_FLOW | CV_MINI )
           && checked( page, 1001 ) && checked( page, 1004 ) && !checked( page, 1000 ) );
    /* Round eight S3: no icons, a font of the view's own. */
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1005, BN_CLICKED ), 0 );
        pump( hab );
    }
    check( "View page: Invisible, the icon view a flowed text view, its format kept",
           page && _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == ( CV_TEXT | CV_FLOW )
           && ( cnr_attr( cnr ) & ( CV_TEXT | CV_FLOW | CV_ICON | CV_NAME ) ) == ( CV_TEXT | CV_FLOW )
           && wrp_wps_folder_icon_format( dir ) == ( CV_NAME | CV_FLOW | CV_MINI ) && checked( page, 1005 ) && !checked( page, 1004 ) );
    {
        char font[64] = "";
        if( page ) type_text( hab, page, 1006, "12.Helv" );
        if( cnr ) WinQueryPresParam( cnr, PP_FONTNAMESIZE, 0, NULL, sizeof( font ), font, QPF_NOINHERIT );
        check( "View page: a font, the open icon view in it", strcmp( font, "12.Helv" ) == 0 );
        if( page ) type_text( hab, page, 1006, "Helv" );
        wrp_wps_folder_font( dir, OPEN_CONTENTS, font, sizeof( font ) );
        check( "View page: a name that is no font not taken", strcmp( font, "12.Helv" ) == 0 );
    }
    /* The tree view's page: lines and normal icons at first (the
     * Reference's TREEVIEW= default). */
    page = nb ? page_window( nb, 1 ) : NULLHANDLE;
    check( "View page 2: the tree view's, lines and normal size checked",
           page && checked( page, 1010 ) && checked( page, 1012 ) && _wpQueryFldrAttr( dir, OPEN_TREE ) == ( CV_TREE | CV_ICON | CA_TREELINE ) );
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1011, BN_CLICKED ), 0 );
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1013, BN_CLICKED ), 0 );
        pump( hab );
    }
    check( "View page 2: no lines, small icons", _wpQueryFldrAttr( dir, OPEN_TREE ) == ( CV_TREE | CV_ICON | CV_MINI ) );
    page = nb ? page_window( nb, 2 ) : NULLHANDLE;
    check( "View page 3: the details view's, small size checked (DETAILSVIEW='s default)",
           page && checked( page, 1021 ) && ( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CV_MINI ) );
    if( page ) {
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1020, BN_CLICKED ), 0 );
        pump( hab );
    }
    check( "View page 3: normal size", !( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CV_MINI ) && checked( page, 1020 ) );
    /* Include: the text files only. */
    n = cnr ? cnr_records( cnr ) : 0;
    page = nb ? page_window( nb, 3 ) : NULLHANDLE;
    if( page ) type_text( hab, page, 1100, "*.TXT" );
    check( "Include page: only the objects named shown", n == 4 && cnr_records( cnr ) == 2 );
    /* Background: the bitmap tiled, dark cyan around it. */
    page = nb ? page_window( nb, 5 ) : NULLHANDLE;
    if( page ) {
        type_text( hab, page, 1204, bmp );
        WinSendMsg( page, WM_CONTROL, MPFROM2SHORT( 1202, BN_CLICKED ), 0 );
        WinSendDlgItemMsg( page, 1205, LM_SELECTITEM, MPFROMSHORT( 14 ), MPFROMSHORT( TRUE ) );
        pump( hab );
    }
    image = NULL;
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "Background page: a tiled image and a colour",
           image && stricmp( image, bmp ) == 0 && mode == BACKGROUND_TILED_IMAGE && type == BACKGROUND_IMAGE
           && color == 0x008080 && page && checked( page, 1202 ) );
    got = 0;
    if( cnr ) WinQueryPresParam( cnr, PP_BACKGROUNDCOLOR, 0, NULL, sizeof( got ), &got, QPF_NOINHERIT );
    check( "... the icon view's container holding them (WRP_PP_BACKGROUNDIMAGE, PP_BACKGROUNDCOLOR; ADR-0208)",
           cnr && has_wallpaper( cnr ) && !( cnr_attr( cnr ) & CA_OWNERPAINTBACKGROUND ) && got == 0x008080 );
    if( cnr ) {
        WinInvalidateRect( cnr, NULL, TRUE );
        WinUpdateWindow( cnr );
        pump( hab );
        WinQueryWindowRect( cnr, &r );
    }
    check( "... the bitmap tiled over it", cnr && pel_at( cnr, r.xRight - 3, 2 ) == 0xFF0000 );
    /* Kept in the folder's EA. */
    ea = wrp_wps_read_ea( full, "WARPINE.WPSTATE", &cb );
    {
        ULONG i, k = (ULONG)strlen( bmp );
        BOOL  inc = FALSE, img = FALSE;
        for( i = 0; ea && i + k <= cb; i++ ) {
            if( !inc && i + 6 <= cb && memcmp( ea + i, "*.TXT", 6 ) == 0 ) inc = TRUE;
            if( !img && memcmp( ea + i, bmp, k ) == 0 ) img = TRUE;
        }
        check( "the look kept in the folder's WARPINE.WPSTATE", inc && img );
    }
    if( ea ) SOMFree( ea );
    /* Default on each page. */
    if( nb ) {
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 3 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 5 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 0 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 1 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 2 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
    }
    image = NULL;
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "Default: every object, the system's colour, the non-grid view",
           cnr_records( cnr ) == 4 && image == NULL && type == BACKGROUND_COLOR_ONLY && color == USE_GLOBAL_COLOR
           && _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == CV_ICON && !( cnr_attr( cnr ) & CA_OWNERPAINTBACKGROUND ) );
    {
        char font[64] = "x";
        wrp_wps_folder_font( dir, OPEN_CONTENTS, font, sizeof( font ) );
        check( "Default: the system's font, the tree view's lines and normal icons, the details view's small ones",
               font[0] == '\0' && _wpQueryFldrAttr( dir, OPEN_TREE ) == ( CV_TREE | CV_ICON | CA_TREELINE )
               && ( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CV_MINI ) );
    }
    /* The setup keys. */
    _wpSetup( dir, "ICONVIEW=NONFLOWED,MINI;BACKGROUND=(none),,,C,0 128 128" );
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "wpSetup: ICONVIEW=NONFLOWED,MINI and BACKGROUND=(none),,,C,0 128 128",
           _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == ( CV_NAME | CV_MINI ) && image == NULL
           && type == BACKGROUND_COLOR_ONLY && color == 0x008080 );
    {
        HWND    tree;
        CNRINFO ci;
        char    font[64] = "";
        _wpSetup( dir, "TREEVIEW=NOLINES,INVISIBLE;DETAILSVIEW=NORMAL;ICONVIEW=FLOWED,INVISIBLE;TREEFONT=9.WarpSans" );
        tree = _wpOpen( dir, NULLHANDLE, OPEN_TREE, 0 );
        wrp_wps_folder_font( dir, OPEN_TREE, font, sizeof( font ) );
        check( "wpSetup: TREEVIEW=NOLINES,INVISIBLE, DETAILSVIEW=NORMAL, ICONVIEW=FLOWED,INVISIBLE, TREEFONT=",
               _wpQueryFldrAttr( dir, OPEN_TREE ) == ( CV_TREE | CV_TEXT ) && !( _wpQueryFldrAttr( dir, OPEN_DETAILS ) & CV_MINI )
               && _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == ( CV_TEXT | CV_FLOW ) && strcmp( font, "9.WarpSans" ) == 0 );
        _wpSetup( dir, "TREEVIEW=LINES,NORMAL" );
        memset( &ci, 0, sizeof( ci ) );
        if( tree ) WinSendMsg( WinWindowFromID( WinWindowFromID( tree, FID_CLIENT ), 1 ), CM_QUERYCNRINFO, MPFROMP( &ci ),
                               MPFROMSHORT( sizeof( ci ) ) );
        font[0] = '\0';
        if( tree ) WinQueryPresParam( WinWindowFromID( WinWindowFromID( tree, FID_CLIENT ), 1 ), PP_FONTNAMESIZE, 0, NULL,
                                      sizeof( font ), font, QPF_NOINHERIT );
        check( "TREEVIEW=LINES,NORMAL: the open tree view with lines, normal-size icons and its font",
               tree && ( ci.flWindowAttr & CA_TREELINE ) && ( ci.flWindowAttr & CV_ICON ) && ci.slTreeBitmapOrIcon.cx == 32
               && strcmp( font, "9.WarpSans" ) == 0 );
        _wpSetup( dir, "ICONVIEW=NONGRID,NORMAL;TREEFONT=" );
        check( "ICONVIEW=NORMAL shows the icons again", _wpQueryFldrAttr( dir, OPEN_CONTENTS ) == CV_ICON );
    }
    _wpSetup( dir, "BACKGROUND=?:\\WPSLOOK\\back.bmp,S,3,I" );
    _wpQueryFldrBackground( dir, &image, &mode, &scale, &type, &color );
    check( "wpSetup: BACKGROUND= with a scaled image on the boot drive",
           image && stricmp( image, "C:\\WPSLOOK\\back.bmp" ) == 0 && mode == BACKGROUND_SCALED_IMAGE && scale == 3
           && type == BACKGROUND_IMAGE && color == 0x008080 );
    _wpClose( dir );
    check( "wpDelete: the look folder", _wpDelete( dir, 0 ) == OK_DELETE && !exists( "WPSLOOK" ) );
    junk_look_checks();
}

/* A folder's menu bar (MENUBAR=, wpSetMenuBarVisibility): off by default;
 * on, its views show Folder, Edit, View, Selected and Help, Edit's Select
 * all selects every record, and the Selected pull-down's Settings opens
 * the selected object's Settings view. */
/* A disk's Settings notebook: its Details page on top (the drive, its
 * file system and its space), then the abstract object's pages. */
static void disk_page_checks( HAB hab )
{
    WPObject *disk = _wpclsQueryObject( _WPObject, WinQueryObject( "<WRP_DRIVE_C>" ) );
    HWND      frame, nb, page;
    char      drive[32], fs[64], total[64], free_[64];
    (void)hab;
    if( !disk ) { check( "disk settings: drive C's disk", FALSE ); return; }
    frame = _wpOpen( disk, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "WPDisk: the Details page on top", nb && tab_is( nb, 0, "Details" ) );
    page = nb ? page_window( nb, 0 ) : NULLHANDLE;
    drive[0] = fs[0] = total[0] = free_[0] = '\0';
    if( page ) {
        WinQueryDlgItemText( page, 600, sizeof( drive ), drive );
        WinQueryDlgItemText( page, 601, sizeof( fs ), fs );
        WinQueryDlgItemText( page, 603, sizeof( total ), total );
        WinQueryDlgItemText( page, 604, sizeof( free_ ), free_ );
    }
    check( "Details: the drive and its file system", strcmp( drive, "Drive: C:" ) == 0
           && strncmp( fs, "File system: ", 13 ) == 0 && strlen( fs ) > 13 );
    check( "Details: its total size and free space", strncmp( total, "Total size: ", 12 ) == 0
           && strncmp( free_, "Free space: ", 12 ) == 0 && strstr( total, " KB" ) != NULL );
    _wpClose( disk );
    _wpUnlockObject( disk );
}

/* Round five: the Selected pull-down's Copy and Delete on two selected
 * records: Copy asks one folder for both (one picker, listing every drive
 * the system can read as a root), Delete takes both. */
static void selected_menu_checks( HAB hab, HWND frame )
{
    HWND            client = frame ? WinWindowFromID( frame, FID_CLIENT ) : NULLHANDLE;
    HWND            cnr = client ? WinWindowFromID( client, 1 ) : NULLHANDLE;
    HWND            picker = NULLHANDLE, w, tree = NULLHANDLE;
    HENUM           e;
    PMINIRECORDCORE r;
    ULONG           current, map, d;
    int             roots = 0, readable = 0, pickers = 0;
    char            cls[32], path[4];
    FILESTATUS3     st;
    if( !cnr ) { check( "Selected: a view", FALSE ); return; }
    WinSendMsg( client, WM_COMMAND, MPFROMSHORT( WPMENUID_SELALL ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    WinSendMsg( client, WM_COMMAND, MPFROMSHORT( 0x5000 + WPMENUID_COPY ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    pump( hab );
    e = WinBeginEnumWindows( HWND_DESKTOP );
    while( ( w = WinGetNextWindow( e ) ) != NULLHANDLE ) {
        HWND c = WinWindowFromID( w, FID_CLIENT );
        if( c && WinQueryClassName( c, sizeof( cls ), cls ) && strcmp( cls, "WrpFolderPicker" ) == 0 ) { picker = c; pickers++; }
    }
    WinEndEnumWindows( e );
    check( "Selected, Copy: one folder picker for both", pickers == 1 );
    tree = picker ? WinWindowFromID( picker, 10 ) : NULLHANDLE;
    for( r = tree ? (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) ) : NULL;
         r && r != (PMINIRECORDCORE)-1;
         r = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ) ) ) roots++;
    DosQueryCurrentDisk( &current, &map );
    for( d = 0; d < 26; d++ ) {
        if( !( map & ( 1UL << d ) ) ) continue;
        path[0] = (char)( 'A' + d ); path[1] = ':'; path[2] = '\\'; path[3] = '\0';
        if( DosQueryPathInfo( path, FIL_STANDARD, &st, sizeof( st ) ) == NO_ERROR ) readable++;
    }
    check( "the picker: a root for every drive", roots >= 1 && roots == readable );
    /* OK into the current drive's root (selected first). */
    if( picker ) { WinSendMsg( picker, WM_COMMAND, MPFROMSHORT( DID_OK ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) ); pump( hab ); }
    check( "Selected, Copy: both copied", exists( "\\a.txt" ) && exists( "\\b.txt" ) );
    DosDelete( "\\a.txt" );
    DosDelete( "\\b.txt" );
    WinSendMsg( client, WM_COMMAND, MPFROMSHORT( WPMENUID_SELALL ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    WinSendMsg( client, WM_COMMAND, MPFROMSHORT( 0x5000 + WPMENUID_DELETE ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    pump( hab );
    check( "Selected, Delete: both deleted", !exists( "WPSBAR\\a.txt" ) && !exists( "WPSBAR\\b.txt" ) );
}

static void menu_bar_checks( HAB hab )
{
    char            full[CCHMAXPATH], text[32];
    WPFolder       *dir;
    WPObject       *a;
    HWND            frame, bar, client, cnr, menu;
    PMINIRECORDCORE r;
    int             selected = 0;
    DosCreateDir( "WPSBAR", NULL );
    make_file( "WPSBAR\\a.txt", "a" );
    make_file( "WPSBAR\\b.txt", "b" );
    DosQueryPathInfo( "WPSBAR", FIL_QUERYFULLNAME, full, sizeof( full ) );
    dir = _wpclsQueryFolder( _WPObject, full, FALSE );
    if( !dir ) { check( "menu bar: a folder", FALSE ); return; }
    frame = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    check( "wpQueryMenuBarVisibility: off by default, no menu bar in the view",
           _wpQueryMenuBarVisibility( dir ) == MENUBAR_OFF && frame && !WinWindowFromID( frame, FID_MENU ) );
    _wpClose( dir );
    check( "MENUBAR=YES", _wpSetup( dir, "MENUBAR=YES" ) && _wpQueryMenuBarVisibility( dir ) == MENUBAR_ON );
    frame = _wpOpen( dir, NULLHANDLE, OPEN_CONTENTS, 0 );
    bar = frame ? WinWindowFromID( frame, FID_MENU ) : NULLHANDLE;
    text[0] = '\0';
    if( bar ) WinSendMsg( bar, MM_QUERYITEMTEXT, MPFROM2SHORT( 0x4F00 + MENU_SELECTEDPULLDOWN, sizeof( text ) ), MPFROMP( text ) );
    check( "the view's menu bar: Folder, Edit, View, Selected and Help",
           bar && (LONG)LONGFROMMR( WinSendMsg( bar, MM_QUERYITEMCOUNT, 0, 0 ) ) == 5 && strcmp( text, "~Selected" ) == 0 );
    menu = _wpDisplayMenu( (WPObject *)dir, NULLHANDLE, NULLHANDLE, NULL, MENU_VIEWPULLDOWN | MENU_NODISPLAY, 0 );
    check( "wpDisplayMenu: the View pull-down", menu && (LONG)LONGFROMMR( WinSendMsg( menu, MM_QUERYITEMCOUNT, 0, 0 ) ) == 6
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_DETAILS, FALSE ), 0 ) );
    if( menu ) WinDestroyWindow( menu );
    /* Round five: Arrange's choices, the Help pull-down's four items, the
     * Selected pull-down's Copy, Move and Delete. */
    menu = _wpDisplayMenu( (WPObject *)dir, NULLHANDLE, NULLHANDLE, NULL, MENU_VIEWPULLDOWN | MENU_NODISPLAY, 0 );
    check( "View, Arrange: Standard, Grid and Selected only",
           menu && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_ARRANGE, TRUE ), 0 )
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( 0x4E03, TRUE ), 0 )
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( 0x4E04, TRUE ), 0 ) );
    if( menu ) WinDestroyWindow( menu );
    menu = _wpDisplayMenu( (WPObject *)dir, NULLHANDLE, NULLHANDLE, NULL, MENU_HELPPULLDOWN | MENU_NODISPLAY, 0 );
    check( "the Help pull-down: index, general, using and keys help",
           menu && (LONG)LONGFROMMR( WinSendMsg( menu, MM_QUERYITEMCOUNT, 0, 0 ) ) == 4
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_HELPKEYS, FALSE ), 0 ) );
    if( menu ) WinDestroyWindow( menu );
    menu = _wpDisplayMenu( (WPObject *)dir, NULLHANDLE, NULLHANDLE, NULL, MENU_SELECTEDPULLDOWN | MENU_NODISPLAY, 0 );
    check( "the Selected pull-down: Copy, Move and Delete",
           menu && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( 0x5000 + WPMENUID_COPY, FALSE ), 0 )
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( 0x5000 + WPMENUID_MOVE, FALSE ), 0 )
           && WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( 0x5000 + WPMENUID_DELETE, FALSE ), 0 ) );
    if( menu ) WinDestroyWindow( menu );
    client = frame ? WinWindowFromID( frame, FID_CLIENT ) : NULLHANDLE;
    cnr = client ? WinWindowFromID( client, 1 ) : NULLHANDLE;
    if( client ) WinSendMsg( client, WM_COMMAND, MPFROMSHORT( WPMENUID_SELALL ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    for( r = cnr ? (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_SELECTED ) ) : NULL;
         r && r != (PMINIRECORDCORE)-1;
         r = (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORDEMPHASIS, MPFROMP( r ), MPFROMSHORT( CRA_SELECTED ) ) ) selected++;
    check( "Edit, Select all: every record selected", selected == 2 );
    if( client ) WinSendMsg( client, WM_COMMAND, MPFROMSHORT( WPMENUID_DESELALL ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    DosQueryPathInfo( "WPSBAR\\a.txt", FIL_QUERYFULLNAME, full, sizeof( full ) );
    a = _wpclsQueryObjectFromPath( _WPFileSystem, full );
    check( "wpDisplayMenu: no folder pull-down for an object that is no folder",
           a && !_wpDisplayMenu( a, NULLHANDLE, NULLHANDLE, NULL, MENU_EDITPULLDOWN | MENU_NODISPLAY, 0 ) );
    r = cnr ? (PMINIRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) ) : NULL;
    if( r && r != (PMINIRECORDCORE)-1 ) WinSendMsg( cnr, CM_SETRECORDEMPHASIS, MPFROMP( r ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );
    if( client ) WinSendMsg( client, WM_COMMAND, MPFROMSHORT( 0x5000 + WPMENUID_PROPERTIES ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    pump( hab );
    check( "Selected, Settings: the selected object's Settings view", a && _wpFindUseItem( a, USAGE_OPENVIEW, NULL ) != NULL );
    if( a ) { _wpClose( a ); _wpUnlockObject( a ); }
    selected_menu_checks( hab, frame );
    _wpClose( dir );
    check( "wpSetMenuBarVisibility: MENUBAR_DEFAULT is off, a bad value refused",
           _wpSetMenuBarVisibility( dir, MENUBAR_DEFAULT ) && _wpQueryMenuBarVisibility( dir ) == MENUBAR_OFF
           && !_wpSetMenuBarVisibility( dir, 7 ) );
    check( "wpDelete: the menu bar folder", _wpDelete( dir, 0 ) == OK_DELETE && !exists( "WPSBAR" ) );
}

/* Whether `text` fits in the width of control `id` of `page`. */
static BOOL fits( HWND page, ULONG id, PSZ text )
{
    HWND   item = page ? WinWindowFromID( page, id ) : NULLHANDLE;
    HPS    hps = item ? WinGetPS( item ) : NULLHANDLE;
    POINTL box[TXTBOX_COUNT];
    RECTL  rc;
    BOOL   ok = hps && GpiQueryTextBox( hps, (LONG)strlen( text ), text, TXTBOX_COUNT, box ) && WinQueryWindowRect( item, &rc )
                && box[TXTBOX_TOPRIGHT].x - box[TXTBOX_TOPLEFT].x <= rc.xRight - rc.xLeft;
    if( hps ) WinReleasePS( hps );
    return( ok );
}

/* A package's Package page (ADR-0165; the test signs PKG.WAP): its ID,
 * version and program, and the signer's fingerprint, above the File
 * pages. */
static void package_page_checks( HAB hab )
{
    char      text[80];
    WPObject *pkg = _wpclsQueryObjectFromPath( _WPFileSystem, "C:\\PKG.WAP" );
    HWND      frame, nb, page;
    const char *f;
    int       i, ok;
    (void)hab;
    if( !pkg ) { check( "settings: a package", FALSE ); return; }
    frame = _wpOpen( pkg, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "a package: a Package page above File (three pages), Menu, Window and General",
           nb && pages( nb ) == 7 && tab_is( nb, 0, "Package" ) && tab_is( nb, 1, "File" ) && tab_is( nb, 4, "Menu" ) );
    page = nb ? page_window( nb, 0 ) : NULLHANDLE;
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 530, sizeof( text ), text );
    check( "the Package page: the ID", strcmp( text, "ID: org.warpine.tests.icons" ) == 0 );
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 532, sizeof( text ), text );
    check( "... and the program", strcmp( text, "Program: APP.EXE" ) == 0 );
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 533, sizeof( text ), text );
    /* "Signed by: " and ten groups of four digits on two lines, as `wap
     * verify` shows an OpenPGP key: never the old key beside it. */
    ok = strncmp( text, "Signed by: ", 11 ) == 0 && strlen( text ) == 11 + 24 && fits( page, 533, text );
    strcat( text, " " );
    if( page ) WinQueryDlgItemText( page, 534, 40, text + strlen( text ) );
    f = text + 11;
    ok = ok && strlen( f ) == 49;
    for( i = 0; ok && i < 49; i++ ) ok = ( i % 5 == 4 ) ? f[i] == ' ' : isxdigit( (unsigned char)f[i] ) != 0;
    check( "... and the signer's fingerprint", ok );
    check( "... neither line cut off", ok && fits( page, 534, f + 25 ) );
    _wpClose( pkg );
    _wpUnlockObject( pkg );
}

/* Page `n`'s status line text into `buf` (cap bytes). */
static void status_of( HWND nb, ULONG n, char *buf, ULONG cap )
{
    BOOKTEXT bt;
    bt.pString = buf;
    bt.textLen = cap;
    buf[0] = '\0';
    WinSendMsg( nb, BKM_QUERYSTATUSLINETEXT, MPFROMLONG( page_at( nb, n ) ), MPFROMP( &bt ) );
}

/* The .HISTORY of the Guide's example: an EAT_MVMT of two EAT_ASCII
 * entries. */
static const unsigned char file_history[] = {
    0xDF, 0xFF, 0, 0, 2, 0,
    0xFD, 0xFF, 23, 0, 'J', 'o', 'e', ' ', ' ', ' ', ' ', 'C', 'r', 'e', 'a', 't', 'e', 'd', ' ', ' ', '2', '/', '1', '0', '/', '8', '8',
    0xFD, 0xFF, 23, 0, 'H', 'a', 'r', 'r', 'y', ' ', ' ', 'C', 'h', 'a', 'n', 'g', 'e', 'd', ' ', ' ', '2', '/', '1', '1', '/', '8', '8',
};

/* The key phrases "ABC Inc." and "Salesman A" as libwps writes them: an
 * EAT_MVST naming EAT_ASCII once. */
static const unsigned char file_keys[] = {
    0xDE, 0xFF, 0, 0, 2, 0, 0xFD, 0xFF,
    8, 0, 'A', 'B', 'C', ' ', 'I', 'n', 'c', '.',
    10, 0, 'S', 'a', 'l', 'e', 's', 'm', 'a', 'n', ' ', 'A',
};

/* A data file's File pages (physical name and subject; dates and sizes;
 * comments, key phrases, history and flags, kept in .SUBJECT, .COMMENTS,
 * .KEYPHRASES, .HISTORY and the attributes), their page numbers, and the
 * General page's Template box. */
static void file_page_checks( HAB hab )
{
    char      full[CCHMAXPATH], text[80];
    WPObject *file;
    HWND      frame, nb, page;
    FILESTATUS3 st;
    make_file( "WPSFILE.TXT", "twelve bytes" );
    DosQueryPathInfo( "WPSFILE.TXT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, full );
    if( !file ) { check( "settings: a data file", FALSE ); return; }
    wrp_wps_write_ea( full, ".HISTORY", file_history, sizeof( file_history ) );
    frame = _wpOpen( file, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    check( "WPDataFile: File (three pages), Menu, Window and General pages",
           nb && pages( nb ) == 6 && tab_is( nb, 0, "File" ) && tab_is( nb, 3, "Menu" ) && tab_is( nb, 4, "Window" )
           && tab_is( nb, 5, "General" ) );
    {
        char a[24], b[24], c[24];
        if( nb ) { status_of( nb, 0, a, sizeof( a ) ); status_of( nb, 2, b, sizeof( b ) ); status_of( nb, 5, c, sizeof( c ) ); }
        check( "page numbers: File's \"Page 1 of 3\" ... \"Page 3 of 3\", none for General alone",
               nb && !strcmp( a, "Page 1 of 3" ) && !strcmp( b, "Page 3 of 3" ) && !c[0] );
    }
    page = nb ? page_window( nb, 0 ) : NULLHANDLE;
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 500, sizeof( text ), text );
    check( "File page 1: the physical name", strcmp( text, full ) == 0 );
    if( page ) type_text( hab, page, 501, "Lunch notes" );
    page = nb ? page_window( nb, 1 ) : NULLHANDLE;
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 513, sizeof( text ), text );
    check( "File page 2: the file size", strcmp( text, "File size: 12 bytes" ) == 0 );
    page = nb ? page_window( nb, 2 ) : NULLHANDLE;
    if( page ) type_text( hab, page, 520, "for Friday" );
    if( page ) { WinSendDlgItemMsg( page, 522, BM_CLICK, MPFROMSHORT( TRUE ), 0 ); pump( hab ); }
    check( "File page 3: Read only sets the attribute",
           page && checked( page, 522 ) && !DosQueryPathInfo( full, FIL_STANDARD, &st, sizeof( st ) )
           && ( st.attrFile & FILE_READONLY ) );
    if( page ) { WinSendDlgItemMsg( page, 522, BM_CLICK, MPFROMSHORT( TRUE ), 0 ); pump( hab ); }
    {
        char item[40] = "";
        HWND list = page ? WinWindowFromID( page, 526 ) : NULLHANDLE;
        if( list ) WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( 1, sizeof( item ) ), MPFROMP( item ) );
        check( "File page 3: the history's entries, read only",
               list && (LONG)LONGFROMMR( WinSendMsg( list, LM_QUERYITEMCOUNT, 0, 0 ) ) == 2 && !strcmp( item, "Harry  Changed  2/11/88" ) );
        /* Round nine S5: Add dates a new entry and appends it to the
         * .HISTORY list, the Guide's two entries kept. */
        if( page ) { WinSetDlgItemText( page, 527, "Sally Printed" ); command( hab, page, 528 ); }
        {
            DATETIME       now;
            char           want[40];
            ULONG          cb = 0;
            unsigned char *v = wrp_wps_read_ea( full, ".HISTORY", &cb );
            USHORT         count = 0;
            DosGetDateTime( &now );
            sprintf( want, "Sally Printed %04u-%02u-%02u", (unsigned)now.year, (unsigned)now.month, (unsigned)now.day );
            item[0] = '\0';
            if( list ) WinSendMsg( list, LM_QUERYITEMTEXT, MPFROM2SHORT( 2, sizeof( item ) ), MPFROMP( item ) );
            if( v && cb >= 6 ) memcpy( &count, v + 4, 2 );
            check( "File page 3: Add appends a dated .HISTORY entry, the others kept",
                   v && count == 3 && cb > sizeof( file_history ) && !memcmp( v + 6, file_history + 6, sizeof( file_history ) - 6 )
                   && (LONG)LONGFROMMR( WinSendMsg( list, LM_QUERYITEMCOUNT, 0, 0 ) ) == 3 && !strcmp( item, want ) );
            if( v ) SOMFree( v );
        }
    }
    if( page ) type_text( hab, page, 525, " ABC Inc.;Salesman A ; " );
    {
        ULONG          cb = 0;
        unsigned char *v = wrp_wps_read_ea( full, ".KEYPHRASES", &cb );
        check( "File page 3: key phrases written to .KEYPHRASES, an EAT_MVST, trimmed",
               v && cb == sizeof( file_keys ) && !memcmp( v, file_keys, cb ) );
        if( v ) SOMFree( v );
    }
    page = nb ? page_window( nb, 5 ) : NULLHANDLE;
    if( page ) { WinSendDlgItemMsg( page, 101, BM_CLICK, MPFROMSHORT( TRUE ), 0 ); pump( hab ); }
    check( "General page: Template marks the object a template",
           page && checked( page, 101 ) && ( _wpQueryStyle( file ) & OBJSTYLE_TEMPLATE ) );
    if( page ) { WinSendDlgItemMsg( page, 101, BM_CLICK, MPFROMSHORT( TRUE ), 0 ); pump( hab ); }
    _wpClose( file );
    /* Opened again: what the pages wrote is read back from the EAs. */
    frame = _wpOpen( file, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    text[0] = '\0';
    if( nb && ( page = page_window( nb, 0 ) ) ) WinQueryDlgItemText( page, 501, sizeof( text ), text );
    check( "the subject kept in .SUBJECT", strcmp( text, "Lunch notes" ) == 0 );
    text[0] = '\0';
    if( nb && ( page = page_window( nb, 2 ) ) ) WinQueryDlgItemText( page, 520, sizeof( text ), text );
    check( "the comments kept in .COMMENTS", strcmp( text, "for Friday" ) == 0 );
    text[0] = '\0';
    if( page ) WinQueryDlgItemText( page, 525, sizeof( text ), text );
    check( "the key phrases read back from .KEYPHRASES", strcmp( text, "ABC Inc.; Salesman A" ) == 0 );
    {
        ULONG cb = 0;
        if( page ) {
            WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 2 ) ), 0 );
            press( hab, nb, WPSETTINGS_DEFAULT );
        }
        check( "File page 3: Default clears the key phrases, the history stays",
               page && !wrp_wps_read_ea( full, ".KEYPHRASES", &cb ) && wrp_wps_read_ea( full, ".HISTORY", &cb ) );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 0 ) ), 0 );
    }
    if( nb && ( page = page_window( nb, 0 ) ) ) press( hab, nb, WPSETTINGS_DEFAULT );
    text[0] = 'x';
    if( page ) WinQueryDlgItemText( page, 501, sizeof( text ), text );
    check( "File page 1: Default clears the subject", text[0] == '\0' && !( _wpQueryStyle( file ) & OBJSTYLE_TEMPLATE ) );
    _wpClose( file );
    check( "wpDelete: the data file", _wpDelete( file, 0 ) == OK_DELETE && !exists( "WPSFILE.TXT" ) );
}

/* Key phrases the page cannot hold whole (an entry that is no text, a
 * phrase with the separator in it) are shown and never written back (code
 * review 2026-12-17). */
static void kept_phrases_checks( HAB hab )
{
    static const unsigned char mixed[] = {
        0xDF, 0xFF, 0, 0, 3, 0, 0xFD, 0xFF, 3, 0, 'o', 'n', 'e', 0xFE, 0xFF, 2, 0, 1, 2, 0xFD, 0xFF, 3, 0, 'a', ';', 'b',
    };
    char           full[CCHMAXPATH], text[40] = "";
    WPObject      *file;
    HWND           frame, nb, page;
    ULONG          cb = 0;
    unsigned char *v;
    make_file( "WPSKEYS.TXT", "x" );
    DosQueryPathInfo( "WPSKEYS.TXT", FIL_QUERYFULLNAME, full, sizeof( full ) );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, full );
    if( !file ) { check( "kept key phrases: a data file", FALSE ); return; }
    wrp_wps_write_ea( full, ".KEYPHRASES", mixed, sizeof( mixed ) );
    frame = _wpOpen( file, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    page = nb ? page_window( nb, 2 ) : NULLHANDLE;
    if( page ) {
        WinQueryDlgItemText( page, 525, sizeof( text ), text );
        type_text( hab, page, 525, "typed" );
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 2 ) ), 0 );
        press( hab, nb, WPSETTINGS_DEFAULT );
        press( hab, nb, WPSETTINGS_UNDO );
    }
    v = wrp_wps_read_ea( full, ".KEYPHRASES", &cb );
    check( "key phrases the page cannot hold whole: shown, the EA kept through typing, Default and Undo",
           page && strcmp( text, "one; a;b" ) == 0 && v && cb == sizeof( mixed ) && !memcmp( v, mixed, cb ) );
    if( v ) SOMFree( v );
    _wpClose( file );
    _wpDelete( file, 0 );
}

/* Answers the file dialog Find... opens: the message posts itself again
 * until the dialog's own loop dispatches it with the dialog there. */
#define WM_PICK   ( WM_USER + 77 )
#define MAX_PICKS 1000
static ULONG picked;
static MRESULT EXPENTRY pick_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PICK ) {
        HWND dlg = WinQueryActiveWindow( HWND_DESKTOP );
        if( dlg && WinWindowFromID( dlg, DID_FILENAME_ED ) ) {
            picked++;
            WinSetDlgItemText( dlg, DID_FILENAME_ED, "C:\\ICONPICK.TXT" );
            WinPostMsg( dlg, WM_COMMAND, MPFROMSHORT( DID_OK ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
        } else if( LONGFROMMP( mp1 ) < MAX_PICKS ) {
            DosSleep( 5 );
            WinPostMsg( hwnd, WM_PICK, MPFROMLONG( LONGFROMMP( mp1 ) + 1 ), 0 );
        }
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The General page's icon file (round eight S4): a name typed into its
 * entry (as Find... puts it there) gives the object that file's icon, a
 * name without one is not taken, Undo puts the class's icon back. */
static void general_icon_checks( HAB hab )
{
    WPObject *card = (WPObject *)_wpclsNew( _Card, "Pictured", "", NULL, FALSE );
    HWND      frame, nb, page = NULLHANDLE;
    HPOINTER  plain;
    ULONG     i;
    char      text[40];
    make_file( "C:\\ICONPICK.TXT", "x" );
    if( !card ) { check( "the General page's icon: a card", FALSE ); return; }
    /* The class's icon (a .TXT file's may look the same: told apart by
     * handle and by OBJSTYLE_NOTDEFAULTICON). */
    plain = _wpclsQueryIcon( (M_WPObject *)_somGetClass( card ) );
    frame = _wpOpen( card, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    for( i = 0; nb && i < pages( nb ); i++ ) if( tab_is( nb, i, "General" ) ) break;
    if( nb && i < pages( nb ) ) {
        WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, i ) ), 0 );
        page = page_window( nb, i );
    }
    check( "General page: Find... beside the icon, an empty icon file",
           page && WinWindowFromID( page, 104 ) && WinQueryDlgItemText( page, 103, sizeof( text ), text ) == 0 );
    if( page ) type_text( hab, page, 103, "C:\\NOSUCH.ICO" );
    check( "... a file with no icon not taken",
           _wpQueryIcon( card ) == plain && !( _wpQueryStyle( card ) & OBJSTYLE_NOTDEFAULTICON ) );
    if( page ) type_text( hab, page, 103, "C:\\ICONPICK.TXT" );
    check( "... a file's icon taken when it is typed",
           _wpQueryIcon( card ) != plain && ( _wpQueryStyle( card ) & OBJSTYLE_NOTDEFAULTICON ) );
    if( page ) type_text( hab, page, 103, "" );
    if( page && _wpQueryIcon( card ) == plain ) {
        HWND helper;
        WinRegisterClass( hab, "WpsPick", pick_proc, 0, 0 );
        helper = WinCreateWindow( HWND_OBJECT, "WpsPick", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 1, NULL, NULL );
        WinPostMsg( helper, WM_PICK, 0, 0 );
        press( hab, page, 104 );
        WinDestroyWindow( helper );
    }
    check( "... Find... clicked: the file picked in its dialog taken",
           picked == 1 && _wpQueryIcon( card ) != plain && ( _wpQueryStyle( card ) & OBJSTYLE_NOTDEFAULTICON ) );
    if( nb ) press( hab, nb, WPSETTINGS_UNDO );
    text[0] = 'x';
    if( page ) WinQueryDlgItemText( page, 103, sizeof( text ), text );
    check( "... Undo: the class's icon and no file again",
           _wpQueryIcon( card ) == plain && !( _wpQueryStyle( card ) & OBJSTYLE_NOTDEFAULTICON ) && !text[0] );
    _wpClose( card );
    _wpFree( card );
}

static void settings_checks( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    SIZEL s, bad = { 0, 10 }, mine = { 240, 160 };
    check( "wpclsQuerySettingsPageSize: Warpine's 220 x 150",
           _wpclsQuerySettingsPageSize( _WPObject, &s ) && s.cx == 220 && s.cy == 150 );
    check( "wpclsSetSettingsPageSize: one class's own size, a bad size refused",
           !_wpclsSetSettingsPageSize( _Note, &bad ) && _wpclsSetSettingsPageSize( _Note, &mine )
           && _wpclsQuerySettingsPageSize( _Note, &s ) && s.cx == 240 && s.cy == 160
           && _wpclsQuerySettingsPageSize( _WPObject, &s ) && s.cx == 220 );
    window_page_checks( hab );
    own_page_checks( hab );
    program_page_checks( hab );
    sort_page_checks( hab );
    view_sort_checks();
    details_class_checks( hab );
    file_icon_and_save_checks();
    folder_look_checks( hab );
    background_rle_checks( hab );
    desktop_wallpaper_checks();
    usable_name_checks();
    details_lock_checks();
    archive_checks( hab );
    foreign_drag_checks( hab );
    folder_menu_checks( hab );
    file_page_checks( hab );
    general_icon_checks( hab );
    kept_phrases_checks( hab );
    package_page_checks( hab );
    disk_page_checks( hab );
    menu_bar_checks( hab );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* Wait (up to 10 s) until `prog` runs no program. */
static void wait_for_runs( HAB hab, WPObject *prog )
{
    QMSG q;
    int  i;
    for( i = 0; i < 100 && _wpFindUseItem( prog, USAGE_OPENVIEW, NULL ); i++ ) {
        while( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
        DosSleep( 100 );
    }
}

/* The size of file `name`, or -1. */
static LONG file_size( const char *name )
{
    FILESTATUS3 fs;
    return( DosQueryPathInfo( name, FIL_STANDARD, &fs, sizeof( fs ) ) ? -1 : (LONG)fs.cbFile );
}

/* A file dropped on the program object `prog` (details `set`), as from
 * another program (its path), and on a shadow of it: each starts the
 * program with the file's name in place of "%*" ("dropped" mode writes
 * "dropped" into it); the name holds a space, so it is quoted. */
static void drop_on_program( HAB hab, WPObject *prog, PROGDETAILS *set )
{
    WPObject *file, *sh;
    PDRAGINFO pdi;
    DRAGITEM  it;
    MRESULT   mr;
    set->pszParameters = "dropped %*";
    _wpSetProgDetails( (WPProgram *)prog, set );
    make_file( "DROP ME.TXT", "x" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "DROP ME.TXT" );
    pdi = DrgAllocDraginfo( 1 );
    memset( &it, 0, sizeof( it ) );
    if( !file || !pdi || !_wpFormatDragItem( file, &it ) ) {
        check( "drop on a program: a file to drop", FALSE );
        return;
    }
    DrgSetDragitem( pdi, &it, sizeof( it ), 0 );
    pdi->hwndSource = NULLHANDLE;
    pdi->usOperation = DO_DEFAULT;
    mr = _wpDragOver( prog, NULLHANDLE, pdi );
    check( "wpDragOver: a program object takes a file", SHORT1FROMMR( mr ) == DOR_DROP );
    check( "wpDrop: the program started with the file's name",
           (LONG)LONGFROMMR( _wpDrop( prog, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE );
    wait_for_runs( hab, prog );
    check( "... which it wrote into (the quoted name in place of %*)", file_size( "DROP ME.TXT" ) == 7 );
    make_file( "DROP ME.TXT", "x" );
    sh = _wpCreateShadowObject( prog, NULL, FALSE );
    check( "wpDragOver: a shadow asks its program object",
           sh && SHORT1FROMMR( _wpDragOver( sh, NULLHANDLE, pdi ) ) == DOR_DROP );
    check( "wpDrop: dropped on the shadow, the program started",
           sh && (LONG)LONGFROMMR( _wpDrop( sh, NULLHANDLE, pdi, DrgQueryDragitemPtr( pdi, 0 ) ) ) == RC_DROP_ITEMCOMPLETE );
    wait_for_runs( hab, prog );
    check( "... and wrote into the file", file_size( "DROP ME.TXT" ) == 7 );
    if( sh ) _wpDelete( sh, 0 );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
    _wpDelete( file, 0 );
}

/* Data files opened with their associated program `prog` (its parameters
 * "dropped %*"): by a name filter, by a type; a file with neither has no
 * program. */
static void open_with_association( HAB hab, WPObject *prog )
{
    WPObject *file, *other;
    ULONG     how = 0;
    char      match[64];
    make_file( "ASSOC.ASC", "x" );
    make_file( "ASSOC.ZZZ", "x" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "ASSOC.ASC" );
    other = _wpclsQueryObjectFromPath( _WPFileSystem, "ASSOC.ZZZ" );
    if( !file || !other || !_somIsA( file, _WPDataFile ) ) {
        check( "associations: data files", FALSE );
        return;
    }
    _wpSetAssociationFilter( (WPProgram *)prog, "*.TXT, *.asc" );
    match[0] = '\0';
    check( "wpQueryAssociatedProgram: by a name filter",
           _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), (PSZ)-1 ) == prog
           && how == 1 && strcmp( match, "*.asc" ) == 0 );
    check( "wpQueryAssociatedProgram: none for a file nothing names",
           _wpQueryAssociatedProgram( (WPDataFile *)other, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == NULL );
    check( "WPDataFile: its default view OPEN_RUNNING", _wpQueryDefaultView( file ) == OPEN_RUNNING );
    check( "wpViewObject: the file opened with its program",
           _wpViewObject( file, NULLHANDLE, OPEN_DEFAULT, 0 ) != NULLHANDLE );
    wait_for_runs( hab, prog );
    check( "... which wrote into it", file_size( "ASSOC.ASC" ) == 7 );
    {
        HWND menu = _wpDisplayMenu( file, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        HWND none = _wpDisplayMenu( other, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
        char title[40];
        title[0] = '\0';
        if( menu ) WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( WPMENUID_OPENAS_FIRST, sizeof( title ) ), MPFROMP( title ) );
        check( "wpModifyPopupMenu: Open as after Open, its program by title",
               menu && SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION, MPFROMSHORT( 1 ), 0 ) ) == WPMENUID_OPENAS
               && strcmp( title, "Runner" ) == 0
               && !(BOOL)LONGFROMMR( WinSendMsg( menu, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_OPENAS_FIRST + 1, TRUE ), 0 ) ) );
        check( "... no Open as for a file no program claims",
               none && !(BOOL)LONGFROMMR( WinSendMsg( none, MM_ISITEMVALID, MPFROM2SHORT( WPMENUID_OPENAS, FALSE ), 0 ) ) );
        if( menu ) WinDestroyWindow( menu );
        if( none ) WinDestroyWindow( none );
        make_file( "ASSOC.ASC", "x" );
        check( "wpMenuItemSelected: an Open as item starts its program with the file",
               _wpMenuItemSelected( file, NULLHANDLE, WPMENUID_OPENAS_FIRST ) );
        wait_for_runs( hab, prog );
        check( "... which wrote into it", file_size( "ASSOC.ASC" ) == 7 );
    }
    _wpSetAssociationFilter( (WPProgram *)prog, "" );
    _wpSetAssociationType( (WPProgram *)prog, "Warpine Note,Plain Text" );
    _wpSetType( (WPFileSystem *)other, "Warpine Note", NULL );
    check( "wpQueryAssociatedProgram: by the file's type",
           _wpQueryAssociatedProgram( (WPDataFile *)other, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == prog
           && how == 2 && strcmp( match, "Warpine Note" ) == 0 );
    check( "wpQueryAssociatedProgram: a file without a type takes the default type (-1)",
           _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), (PSZ)-1 ) == prog
           && how == 2 && strcmp( match, "Plain Text" ) == 0
           && _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == NULL );
    _wpSetAssociationType( (WPProgram *)prog, "" );
    _wpDelete( file, 0 );
    _wpDelete( other, 0 );
}

/* The index of the item with text `t` in list `id` of `page`; -1 when none. */
static SHORT list_index( HWND page, ULONG id, const char *t )
{
    SHORT n = (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, id, LM_QUERYITEMCOUNT, 0, 0 ) ), i;
    char  text[64];
    for( i = 0; i < n; i++ ) {
        text[0] = '\0';
        WinSendDlgItemMsg( page, id, LM_QUERYITEMTEXT, MPFROM2SHORT( i, sizeof( text ) ), MPFROMP( text ) );
        if( strcmp( text, t ) == 0 ) return( i );
    }
    return( -1 );
}

/* Item `t` of list `from` selected, then button `button` pressed. */
static void menu_pick( HAB hab, HWND page, ULONG from, const char *t, ULONG button )
{
    SHORT at = list_index( page, from, t );
    if( at >= 0 ) WinSendDlgItemMsg( page, from, LM_SELECTITEM, MPFROMSHORT( at ), MPFROMSHORT( TRUE ) );
    command( hab, page, button );
}

/* A data file's own associations (*pulHowMatched 0, round seven S4):
 * programs added on its Menu page, given before a name filter's, listed
 * first in Open as, kept in its WARPINE.WPSTATE EA; Remove and Default. */
static void menu_page_checks( HAB hab, WPObject *prog )
{
    WPObject      *file, *second;
    HWND           frame, nb, page, menu;
    ULONG          how = 9, cb = 0;
    char           match[64], title[40], hex[16];
    unsigned char *ea;
    second = _wpclsNew( _WPProgram, "Second", "EXENAME=C:\\NONE.EXE", NULL, FALSE );
    make_file( "MENU.QQQ", "x" );
    file = _wpclsQueryObjectFromPath( _WPFileSystem, "MENU.QQQ" );
    if( !file || !second ) { check( "Menu page: a data file and a second program", FALSE ); return; }
    _wpSetAssociationFilter( (WPProgram *)second, "*.QQQ" );
    frame = _wpOpen( file, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    page = nb ? page_window( nb, 3 ) : NULLHANDLE;
    check( "Menu page: every stored program available, none of the file's own yet",
           page && tab_is( nb, 3, "Menu" ) && list_index( page, 900, "Runner" ) >= 0 && list_index( page, 900, "Second" ) >= 0
           && (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, 901, LM_QUERYITEMCOUNT, 0, 0 ) ) == 0 );
    if( page ) menu_pick( hab, page, 900, "Runner", 902 );
    if( page ) menu_pick( hab, page, 900, "Runner", 902 );
    strcpy( match, "x" );
    check( "Menu page: Add (once) makes the program the file's own, *pulHowMatched 0, an empty match",
           page && list_index( page, 901, "Runner" ) == 0
           && (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, 901, LM_QUERYITEMCOUNT, 0, 0 ) ) == 1
           && _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == prog
           && how == 0 && match[0] == '\0' );
    menu = _wpDisplayMenu( file, NULLHANDLE, NULLHANDLE, NULL, MENU_OBJECTPOPUP | MENU_NODISPLAY, 0 );
    title[0] = '\0';
    if( menu ) WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( WPMENUID_OPENAS_FIRST, sizeof( title ) ), MPFROMP( title ) );
    check( "Open as: the file's own program first", strcmp( title, "Runner" ) == 0 );
    title[0] = '\0';
    if( menu ) WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( WPMENUID_OPENAS_FIRST + 1, sizeof( title ) ), MPFROMP( title ) );
    check( "... then the one its name filter names", strcmp( title, "Second" ) == 0 );
    if( menu ) WinDestroyWindow( menu );
    snprintf( hex, sizeof( hex ), "0x%08X", (unsigned)_wpQueryHandle( prog ) );
    ea = wrp_wps_read_ea( (PSZ)"MENU.QQQ", "WARPINE.WPSTATE", &cb );
    {
        ULONG i, n = (ULONG)strlen( hex );
        BOOL  found = FALSE;
        for( i = 0; ea && i + n <= cb && !found; i++ ) found = memcmp( ea + i, hex, n ) == 0;
        check( "... kept by handle in the file's WARPINE.WPSTATE", found );
    }
    if( ea ) SOMFree( ea );
    _wpClose( file );
    frame = _wpOpen( file, NULLHANDLE, OPEN_SETTINGS, 0 );
    nb = frame ? notebook_of( frame ) : NULLHANDLE;
    page = nb ? page_window( nb, 3 ) : NULLHANDLE;
    check( "Menu page: shown again when the notebook opens again", page && list_index( page, 901, "Runner" ) == 0 );
    if( page ) menu_pick( hab, page, 900, "Second", 902 );
    if( page ) menu_pick( hab, page, 901, "Runner", 903 );
    check( "Menu page: Remove takes a program out of the file's own",
           page && list_index( page, 901, "Runner" ) < 0 && list_index( page, 901, "Second" ) == 0
           && _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == second
           && how == 0 );
    if( nb ) { WinSendMsg( nb, BKM_TURNTOPAGE, MPFROMLONG( page_at( nb, 3 ) ), 0 ); press( hab, nb, WPSETTINGS_DEFAULT ); }
    match[0] = '\0';
    check( "Menu page: Default leaves the file none of its own, the name filter's program next",
           page && (SHORT)SHORT1FROMMR( WinSendDlgItemMsg( page, 901, LM_QUERYITEMCOUNT, 0, 0 ) ) == 0
           && _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == second
           && how == 1 && strcmp( match, "*.QQQ" ) == 0 );
    _wpClose( file );
    /* What another program wrote there is read as handles, the rest skipped. */
    _wpSaveString( file, "WPDataFile", 1, "0xZZ,0x123456789,,7" );
    check( "own associations: malformed handles skipped",
           _wpQueryAssociatedProgram( (WPDataFile *)file, OPEN_RUNNING, &how, match, sizeof( match ), NULL ) == second
           && how == 1 );
    _wpDelete( file, 0 );
    _wpDelete( second, 0 );
}

/* libwps: list `obj` in `folder` as holding a lock the caller took (wpsint.h). */
BOOL wrp_wps_add_content_locked( WPFolder *folder, WPObject *obj );

int main( int argc, char **argv )
{
    Note  *note, *plain;
    char   buf[300];
    ULONG  cb, value, rc;
    PBYTE  mem;

    /* The classes first: a class method's token is read from its
     * introducer's ClassData, which the class's making fills (C leaves the
     * order of _wpclsNew( _Card, ... )'s parts open). */
    /* The program objects' runs of this program: end at once, or wait. */
    if( argc > 1 && strcmp( argv[1], "noop" ) == 0 ) return( 0 );
    /* Started from its package (opened from a folder, ADR-0165), told by
     * its module's name, in the package's folder: mark it in the data
     * folder, its current directory, and end, never running the checks
     * (which would open the package again). */
    {
        PTIB tib;
        PPIB pib;
        char self[CCHMAXPATH];
        if( DosGetInfoBlocks( &tib, &pib ) == NO_ERROR
            && DosQueryModuleName( pib->pib_hmte, sizeof( self ), self ) == NO_ERROR
            && strnicmp( self, "C:\\WARPINE\\PACKAGES\\", 20 ) == 0 )
            return( make_file( "OPENED.TXT", "opened" ) ? 0 : 1 );
    }
    if( argc > 1 && strcmp( argv[1], "wait" ) == 0 ) { DosSleep( 10000 ); return( 0 ); }
    if( argc > 2 && strcmp( argv[1], "dropped" ) == 0 ) return( make_file( argv[2], "dropped" ) ? 0 : 1 );
    NoteNewClass( Note_MajorVersion, Note_MinorVersion );
    WPProgramNewClass( WPProgram_MajorVersion, WPProgram_MinorVersion );
    CardNewClass( Card_MajorVersion, Card_MinorVersion );
    WPDataFileNewClass( WPDataFile_MajorVersion, WPDataFile_MinorVersion );
    WPTransientNewClass( WPTransient_MajorVersion, WPTransient_MinorVersion );
    if( argc > 1 && strcmp( argv[1], "save" ) == 0 ) return( save_mode() );
    if( argc > 2 && strcmp( argv[1], "race" ) == 0 ) return( race_mode( argv[2] ) );
    if( argc > 1 && strcmp( argv[1], "racecheck" ) == 0 ) return( race_check_mode() );
    if( argc > 1 && strcmp( argv[1], "dragview" ) == 0 ) return( dragview_mode() );
    if( argc > 1 && strcmp( argv[1], "viewpage" ) == 0 ) return( viewpage_mode( argc > 2 && argv[2][0] >= '0' && argv[2][0] <= '9' ? (ULONG)( argv[2][0] - '0' ) : 1 ) );
    if( argc > 1 && strcmp( argv[1], "load" ) == 0 ) return( load_mode() );
    /* A break on purpose (ADR-0191 addendum, enforcement part 2): an
     * object listed as holding a lock it was never given (a freed one is
     * no longer listed at all). The checked libwps ends the program here,
     * naming the call; the ordinary one goes on. */
    if( argc > 1 && strcmp( argv[1], "brokencheck" ) == 0 ) {
        WPFolder *desk = _wpclsQueryFolder( _WPObject, "<WP_DESKTOP>", FALSE );
        WPObject *unlocked = _wpclsNew( _WPTransient, "Unlocked", "", NULL, FALSE );
        if( !desk || !unlocked ) return( 1 );
        wrp_wps_add_content_locked( desk, unlocked );
        printf( "wps_object_test: no check stopped the program\n" );
        return( 0 );
    }
    check( "wpclsNew: no object of WPObject itself",
           _wpclsNew( _WPObject, "x", "", NULL, FALSE ) == NULL );

    note = (Note *)_wpclsNew( _Note, "", "TEXT=hello^; world;NODELETE=YES;OBJECTID=<WP_NOTE1>;DEFAULTVIEW=SETTINGS",
                              NULL, TRUE );
    check( "wpclsNew: a Note", note != NULL && _somIsA( note, _WPObject ) );
    if( !note ) { printf( "wps_object_test: done %d/%d\n", passed, total ); return( 1 ); }
    check( "wpclsInitData: the class initialized once", note_class_inits == 1 );
    check( "wpInitData: once, from somNew", note_inits == 1 );
    check( "wpclsQueryTitle: the title of an untitled object", strcmp( _wpQueryTitle( note ), "Note pad" ) == 0 );
    check( "wpSetup: the class's TEXT key, ^; a semicolon", strcmp( _queryText( note ), "hello; world" ) == 0 );
    check( "wpSetup: NODELETE beside the class's style",
           _wpQueryStyle( note ) == ( OBJSTYLE_NODELETE | OBJSTYLE_NOPRINT ) );
    check( "wpSetup: OBJECTID", _wpQueryObjectID( note ) && strcmp( _wpQueryObjectID( note ), "<WP_NOTE1>" ) == 0 );
    check( "wpSetup: DEFAULTVIEW=SETTINGS", _wpQueryDefaultView( note ) == OPEN_SETTINGS );
    /* Code review 2026-12-04: values matched as prefixes, so NOPE was NO
     * and YESTERDAY was YES; whole values now, any case. */
    check( "wpSetup: a value is the whole word, NOPE and YESTERDAY nothing",
           _wpSetup( note, "NODELETE=NOPE;NOPRINT=no;NOMOVE=YESTERDAY;DEFAULTVIEW=SETTINGSX" )
           && _wpQueryStyle( note ) == OBJSTYLE_NODELETE && _wpQueryDefaultView( note ) == OPEN_SETTINGS );
    _wpSetStyle( note, OBJSTYLE_NODELETE | OBJSTYLE_NOPRINT );
    check( "wpclsNew: locked, initialized", _wpIsLocked( note ) && _wpIsObjectInitialized( note ) );

    /* wpScanSetupString: the size alone, a buffer too small, a key that
     * is not there. */
    cb = 0;
    check( "wpScanSetupString: the size alone",
           _wpScanSetupString( note, "TITLE=Abc;X=1", "title", NULL, &cb ) && cb == 4 );
    cb = 2;
    check( "wpScanSetupString: a buffer too small",
           !_wpScanSetupString( note, "TITLE=Abc", "TITLE", buf, &cb ) && cb == 4 );
    cb = sizeof( buf );
    DosSetProcessCp( 932 );
    memset( buf, 0, sizeof( buf ) );
    check( "wpScanSetupString: a double-byte character that ends in a caret",
           _wpScanSetupString( note, "TITLE=\x83\x5E;X=1", "TITLE", buf, &cb ) && strcmp( buf, "\x83\x5E" ) == 0
           && ( cb = sizeof( buf ), _wpScanSetupString( note, "TITLE=\x83\x5E;X=1", "X", buf, &cb ) ) && strcmp( buf, "1" ) == 0 );
    DosSetProcessCp( 850 );
    cb = sizeof( buf );
    check( "wpScanSetupString: no such key", !_wpScanSetupString( note, "TITLE=Abc", "TEXT", buf, &cb ) );

    check( "wpSetTitle", _wpSetTitle( note, "Shopping" ) && strcmp( _wpQueryTitle( note ), "Shopping" ) == 0 );
    memset( buf, 'a', 256 );
    buf[256] = '\0';
    check( "wpSetTitle: 256 characters are too many", !_wpSetTitle( note, buf ) && strcmp( _wpQueryTitle( note ), "Shopping" ) == 0 );
    check( "wpSetObjectID: <NAME> only", !_wpSetObjectID( note, "NOTE" ) && _wpSetObjectID( note, "<WP_NOTE2>" ) );

    /* Save and restore: the class's own state through wpSaveString. */
    check( "wpSaveImmediate: wpSaveState", _wpSaveImmediate( note ) );
    _wpSetup( note, "TEXT=changed" );
    check( "wpRestoreState: the saved text back",
           _wpRestoreState( note, 0 ) && strcmp( _queryText( note ), "hello; world" ) == 0 );
    check( "wpSaveLong / wpRestoreLong",
           _wpSaveLong( note, "Main", 7, 0xC0FFEE ) && _wpRestoreLong( note, "Main", 7, &value ) && value == 0xC0FFEE );
    check( "wpRestoreLong: another class's key is not there", !_wpRestoreLong( note, "Other", 7, &value ) );
    cb = 0;
    check( "wpSaveData / wpRestoreData: the size alone, then the data",
           _wpSaveData( note, "Main", 8, (PBYTE)"\1\2\3", 3 ) && _wpRestoreData( note, "Main", 8, NULL, &cb ) && cb == 3
           && _wpRestoreData( note, "Main", 8, (PBYTE)buf, &cb ) && memcmp( buf, "\1\2\3", 3 ) == 0 );

    mem = _wpAllocMem( note, 64, &rc );
    check( "wpAllocMem / wpFreeMem", mem && rc == NO_ERROR && _wpFreeMem( note, mem ) && !_wpFreeMem( note, mem ) );
    check( "wpSetError / wpQueryError", _wpSetError( note, 1234 ) && _wpQueryError( note ) == 1234 );
    check( "wpUnlockObject", _wpUnlockObject( note ) && !_wpIsLocked( note ) && !_wpUnlockObject( note ) );

    /* wpDelete: refused while OBJSTYLE_NODELETE is set. */
    check( "wpDelete: NO_DELETE for OBJSTYLE_NODELETE", _wpDelete( note, 0 ) == NO_DELETE && note_uninits == 0 );
    _wpSetStyle( note, _wpQueryStyle( note ) & ~OBJSTYLE_NODELETE );
    check( "wpDelete: OK_DELETE, the object uninitialized", _wpDelete( note, 0 ) == OK_DELETE && note_uninits == 1 );

    /* An object made by somNew: initialized all the same. */
    plain = NoteNew();
    check( "somNew: wpInitData ran", plain != NULL && note_inits == 2 && note_class_inits == 1 );
    check( "wpQueryDefaultView: the class's (OPEN_SETTINGS)", _wpQueryDefaultView( plain ) == OPEN_SETTINGS );
    check( "wpQueryStyle: the class's style", _wpQueryStyle( plain ) == OBJSTYLE_NOPRINT );
    check( "wpQueryTitle: empty before a title is set", strcmp( _wpQueryTitle( plain ), "" ) == 0 );
    check( "wpFree: wpUnInitData ran", _wpFree( plain ) && note_uninits == 2 );

    /* Each group of checks, then libwps's invariants (ADR-0191 rule 8). */
    {
        static const struct { const char *name; void ( *run )( void ); } groups[] = {
            { "abstract", abstract_checks }, { "icon settings", icon_setting_checks }, { "create", create_checks },
            { "class registry", class_registry_checks }, { "file", file_checks },
            { "folder", folder_checks }, { "view", view_checks }, { "copy and move", copy_move_checks },
            { "listing locks", listing_lock_checks }, { "kept pointers", kept_pointer_checks },
            { "dormant", dormant_checks }, { "added content", added_content_checks }, { "view thread", view_thread_checks }, { "threads", threads_checks }, { "details thread", details_thread_checks }, { "free waits", free_wait_checks }, { "find", find_checks }, { "location", location_checks }, { "same file", same_file_checks }, { "same handle", same_handle_checks },
            { "corrupt records", corrupt_checks }, { "junk records", junk_checks }, { "trash", trash_checks },
            { "LaunchPad", launchpad_checks }, { "drag", drag_checks }, { "drag source", source_checks }, { "DosMove", dos_move_checks },
            { "picker", picker_checks }, { "help", help_checks }, { "drives", drives_checks },
            { "settings", settings_checks },
        };
        unsigned g;
        for( g = 0; g < sizeof( groups ) / sizeof( groups[0] ); g++ ) {
            char why[96], name[160];
            groups[g].run();
            snprintf( name, sizeof( name ), "invariants after the %s checks", groups[g].name );
            if( !wrp_wps_check_invariants( why, sizeof( why ) ) ) printf( "wps_object_test: %s\n", why );
            else why[0] = '\0';
            check( name, why[0] == '\0' );
        }
    }

    printf( "wps_object_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
