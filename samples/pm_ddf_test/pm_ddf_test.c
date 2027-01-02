/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_ddf_test.c - help text a program makes itself, and what the help
 * window tells its program (ADR-0254). The help library, bound as a
 * resource and written to the current directory, has two places for the
 * program's text (`:ddf.`) and a push button of its own.
 *
 *   - HM_NOTIFY when the window and each page open; HM_QUERY_DDF_DATA for
 *     each place, in order; the instance found as IBM's samples find it,
 *     by HM_QUERY sent to what is above the window named
 *   - the Ddf calls: paragraphs, fonts, colours, lists, links, a bitmap,
 *     a metafile; the page's text has them
 *   - HM_INVALIDATE_DDF_DATA asks for one place, or for all, again
 *   - HM_SET_OBJCOM_WINDOW: another window makes the texts;
 *     HM_UPDATE_OBJCOM_WINDOW_CHAIN is the programs' own
 *   - HM_SET_USERDATA and HM_QUERY with HMQW_USERDATA
 *   - HM_CONTROL, and a push button a subclass of the page keeps out;
 *     a push button pressed: HM_NOTIFY with CONTROL_SELECTED
 *   - a menu bar and keys of the program's own: HM_ACTIONBAR_COMMAND, and
 *     HM_TUTORIAL for the Tutorial choice
 *
 *   pm_ddf_test: <name>: ok
 *   pm_ddf_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_ddf_test: done <passed>/<total>". With the argument
 * "look" it shows the page and waits for WM_QUIT.
 */
#define INCL_WIN
#define INCL_WINHELP
#define INCL_GPI
#define INCL_DEV
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_ddf_test.h"

/* What Open Watcom's <pmhelp.h> does not have. */
#ifndef HMBT_NONE
typedef VOID *HDDF;
#define REFERENCE_BY_RES 1
#define HMBT_NONE        1
#define HMLS_SINGLELINE  1
#define ART_LEFT         1
#define ART_CENTER       4
#define CLR_UNCHANGED    (-6)
HDDF APIENTRY DdfInitialize( HWND, ULONG, ULONG );
BOOL APIENTRY DdfPara( HDDF );
BOOL APIENTRY DdfSetFormat( HDDF, ULONG );
BOOL APIENTRY DdfSetTextAlign( HDDF, ULONG );
BOOL APIENTRY DdfSetColor( HDDF, COLOR, COLOR );
BOOL APIENTRY DdfInform( HDDF, PCSZ, ULONG );
BOOL APIENTRY DdfSetFontStyle( HDDF, ULONG );
BOOL APIENTRY DdfHyperText( HDDF, PCSZ, PCSZ, ULONG );
BOOL APIENTRY DdfBeginList( HDDF, ULONG, ULONG, ULONG );
BOOL APIENTRY DdfListItem( HDDF, PCSZ, PCSZ );
BOOL APIENTRY DdfEndList( HDDF );
BOOL APIENTRY DdfText( HDDF, PCSZ );
BOOL APIENTRY DdfMetafile( HDDF, HMF, PRECTL );
BOOL APIENTRY DdfSetFont( HDDF, PCSZ, ULONG, ULONG );
BOOL APIENTRY DdfBitmap( HDDF, HBITMAP, ULONG );
#endif
#ifndef HMQW_USERDATA
#define HMQW_USERDATA 0x00F3
#endif

#define LIBRARY  "DDFTEST.HLP"
#define TUTORIAL "LESSONS.EXE"
#define MAX_LOG  16

static int   passed, total;
static HAB   hab;
static HWND  frame, client, help;
/* What the help window told the application, in order. */
static ULONG notified[MAX_LOG];
static HWND  notified_window[MAX_LOG];
static int   n_notified;
static USHORT asked[MAX_LOG];
static int   n_asked, calls_failed, wrong_instance, answers;
static ULONG bar_command, bar_count, tutor_count, object_asked;
static char  tutor[32];
static BOOL  keep_controls;
static PFNWP page_proc;
static USHORT offered[MAX_LOG];
static int   n_offered;

static void check( const char *what, long got, long want )
{
    total++;
    if( got == want ) {
        passed++;
        printf( "pm_ddf_test: %s: ok\n", what );
    } else {
        printf( "pm_ddf_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
    fflush( stdout );
}

static void forget( void )
{
    n_notified = n_asked = n_offered = 0;
}

static void done( BOOL ok )
{
    if( ok ) return;
    calls_failed++;
    printf( "a Ddf call failed: %lx\n", (unsigned long)WinGetLastError( hab ) & 0xFFFF );
}

/* A bitmap of 32 by 16, blue with a white middle. */
static HBITMAP picture( void )
{
    BITMAPINFOHEADER2 info;
    SIZEL   size = { 0, 0 };
    HDC     hdc = DevOpenDC( hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE );
    HPS     hps = GpiCreatePS( hab, hdc, &size, PU_PELS | GPIA_ASSOC );
    HBITMAP hbm;
    POINTL  at = { 32, 16 };
    RECTL   middle = { 8, 4, 24, 12 };

    memset( &info, 0, sizeof( info ) );
    info.cbFix = 16;
    info.cx = at.x;
    info.cy = at.y;
    info.cPlanes = 1;
    info.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &info, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiSetColor( hps, CLR_BLUE );
    GpiBox( hps, DRO_FILL, &at, 0, 0 );
    WinFillRect( hps, &middle, CLR_WHITE );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( hbm );
}

/* A metafile with a red box. */
static HMF drawing( void )
{
    DEVOPENSTRUC open;
    SIZEL  size = { 0, 0 };
    POINTL at = { 20, 20 }, to = { 80, 50 };
    HDC    hdc;
    HPS    hps;

    memset( &open, 0, sizeof( open ) );
    open.pszDriverName = "DISPLAY";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 2, (PDEVOPENDATA)&open, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &size, PU_PELS | GPIA_ASSOC );
    GpiSetColor( hps, CLR_RED );
    GpiMove( hps, &at );
    GpiBox( hps, DRO_FILL, &to, 0, 0 );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    return( (HMF)DevCloseDC( hdc ) );
}

/* The first place: one of each. */
static void describe( HDDF h )
{
    HBITMAP hbm = picture();
    HMF     hmf = drawing();
    RECTL   size = { 0, 0, 60, 30 };

    done( DdfText( h, "Made by the program, at " ) );
    done( DdfSetFontStyle( h, FM_SEL_BOLD ) );
    done( DdfText( h, "run time" ) );
    done( DdfSetFontStyle( h, 0 ) );
    done( DdfText( h, ".\n" ) );
    done( DdfPara( h ) );
    done( DdfSetColor( h, CLR_UNCHANGED, CLR_RED ) );
    done( DdfText( h, "Red, " ) );
    done( DdfSetColor( h, CLR_DEFAULT, CLR_DEFAULT ) );
    done( DdfSetFont( h, "Courier", 12, 20 ) );
    done( DdfText( h, "Courier " ) );
    done( DdfSetFont( h, NULL, 1, 1 ) );
    done( DdfHyperText( h, "to Plain", "101", REFERENCE_BY_RES ) );
    done( DdfText( h, " " ) );
    done( DdfInform( h, "tell me", 44 ) );
    done( DdfPara( h ) );
    done( DdfBeginList( h, 12, HMBT_NONE, HMLS_SINGLELINE ) );
    done( DdfListItem( h, "Threads", "4" ) );
    done( DdfListItem( h, "Memory", "512 KB" ) );
    done( DdfEndList( h ) );
    done( DdfSetTextAlign( h, TA_CENTER ) );
    done( DdfSetFormat( h, FALSE ) );
    done( DdfPara( h ) );
    done( DdfText( h, "As it\n  stands" ) );
    done( DdfSetFormat( h, TRUE ) );
    done( DdfSetTextAlign( h, TA_LEFT ) );
    done( DdfPara( h ) );
    done( DdfBitmap( h, hbm, ART_LEFT ) );
    done( DdfMetafile( h, hmf, &size ) );
    /* They are copied: they may go now. */
    GpiDeleteBitmap( hbm );
    GpiDeleteMetaFile( hmf );
}

/* HM_QUERY_DDF_DATA, as IBM's example answers it: the instance from what
 * is above the parent of the window asked (`hwnd`). */
static MRESULT make_text( HWND hwnd, ULONG res )
{
    char text[32];
    HWND parent = WinQueryWindow( hwnd, QW_PARENT );
    HWND above = WinQueryWindow( parent, QW_PARENT );
    HWND instance = (HWND)LONGFROMMR( WinSendMsg( above, HM_QUERY, MPFROMSHORT( HMQW_INSTANCE ), 0 ) );
    HDDF h;

    if( n_asked < MAX_LOG ) asked[n_asked++] = (USHORT)res;
    if( instance != help ) wrong_instance++;
    h = DdfInitialize( instance, 0, 0 );
    if( h == 0 ) return( 0 );
    if( res == PLACE_ALL ) {
        describe( h );
    } else {
        sprintf( text, "Answer number %d.", ++answers );
        done( DdfText( h, text ) );
    }
    return( (MRESULT)h );
}

/* The page as the program subclasses it: it looks at the push buttons
 * offered, and keeps its own out when it is told to. */
static MRESULT EXPENTRY on_page( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == HM_CONTROL ) {
        if( n_offered < MAX_LOG ) offered[n_offered++] = SHORT2FROMMP( mp1 );
        if( keep_controls && SHORT2FROMMP( mp1 ) == BUTTON_MORE ) return( 0 );
    }
    return( page_proc( hwnd, msg, mp1, mp2 ) );
}

static MRESULT EXPENTRY object_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == HM_QUERY_DDF_DATA ) {
        object_asked++;
        return( make_text( client, LONGFROMMP( mp2 ) ) );
    }
    if( msg == HM_UPDATE_OBJCOM_WINDOW_CHAIN ) return( MRFROMLONG( HWNDFROMMP( mp1 ) == client && HWNDFROMMP( mp2 ) == frame ? 7 : 1 ) );
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case HM_NOTIFY:
        if( n_notified < MAX_LOG ) {
            notified[n_notified] = LONGFROMMP( mp1 );
            notified_window[n_notified++] = HWNDFROMMP( mp2 );
        }
        /* The page's window, from the first page on. */
        if( SHORT2FROMMP( mp1 ) == OPEN_PAGE && page_proc == 0 ) {
            page_proc = WinSubclassWindow( HWNDFROMMP( mp2 ), on_page );
        }
        return( 0 );
    case HM_QUERY_DDF_DATA:
        return( make_text( hwnd, LONGFROMMP( mp2 ) ) );
    case HM_ACTIONBAR_COMMAND:
        bar_command = SHORT1FROMMP( mp1 );
        bar_count++;
        return( 0 );
    case HM_TUTORIAL:
        tutor_count++;
        strncpy( tutor, (PSZ)PVOIDFROMMP( mp1 ), sizeof( tutor ) - 1 );
        return( 0 );
    case WM_PAINT: {
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        GpiErase( hps );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The help library, from the program's resource to a file. */
static BOOL write_library( void )
{
    PVOID  data;
    ULONG  size, n, action;
    HFILE  file;
    APIRET rc;

    if( DosGetResource( NULLHANDLE, RT_HELPFILE, ID_HELPFILE, &data ) != NO_ERROR ) return( FALSE );
    DosQueryResourceSize( NULLHANDLE, RT_HELPFILE, ID_HELPFILE, &size );
    if( DosOpen( LIBRARY, &file, &action, size, 0, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL ) != NO_ERROR ) return( FALSE );
    rc = DosWrite( file, data, size, &n );
    DosClose( file );
    return( rc == NO_ERROR && n == size );
}

static HWND make_help( void )
{
    HELPINIT init;

    memset( &init, 0, sizeof( init ) );
    init.cb = sizeof( init );
    init.pszHelpWindowTitle = "Live";
    init.pszHelpLibraryName = LIBRARY;
    init.pszTutorialName = TUTORIAL;
    init.idActionBar = ID_OWN_BAR;
    init.idAccelTable = ID_OWN_BAR;
    return( WinCreateHelpInstance( hab, &init ) );
}

static ULONG ask( ULONG what, MPARAM mp2 )
{
    return( (ULONG)LONGFROMMR( WinSendMsg( help, HM_QUERY, MPFROM2SHORT( 0, (USHORT)what ), mp2 ) ) );
}

static ULONG show( USHORT panel )
{
    return( (ULONG)LONGFROMMR( WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( panel ), MPFROMSHORT( HM_RESOURCEID ) ) ) );
}

/* Dispatch what is posted until nothing is left. */
static void pump( void )
{
    QMSG qmsg;
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

/* The push button of the help window named `text`. */
static HWND button( HWND window, const char *text )
{
    HENUM each = WinBeginEnumWindows( window );
    HWND  w, found = NULLHANDLE;
    char  name[32];

    while( ( w = WinGetNextWindow( each ) ) != NULLHANDLE ) {
        name[0] = '\0';
        WinQueryWindowText( w, sizeof( name ), name );
        if( strcmp( name, text ) == 0 ) found = w;
    }
    WinEndEnumWindows( each );
    return( found );
}

static void press( HWND hwnd )
{
    WinSendMsg( hwnd, BM_CLICK, MPFROMSHORT( FALSE ), 0 );
    WinSendMsg( hwnd, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
    pump();
}

static void check_page( HWND view )
{
    static char text[2048];
    static const char *parts[] = { "fills the two places", "Made by the program, at run time.", "Red, Courier to Plain tell me",
                                   "Threads", "512 KB", "As it", "Between them.", "Answer number 1." };
    const char *at = text;
    int i;

    WinQueryWindowText( view, sizeof( text ), text );
    for( i = 0; i < (int)( sizeof( parts ) / sizeof( parts[0] ) ) && at != NULL; i++ ) at = strstr( at, parts[i] );
    check( "the page has the library's text and the program's, in order", at != NULL ? 0 : i, 0 );
    if( at == NULL ) printf( "%s\n", text );
}

static void run_checks( HWND object )
{
    USHORT second = PLACE_COUNT;
    HWND   window, view, more;

    check( "HM_DISPLAY_HELP", show( PANEL_LIVE ), 0 );
    window = ask( HMQW_COVERPAGE, 0 );
    view = ask( HMQW_ACTIVEVIEWPORT, 0 );
    check( "HM_NOTIFY: the window, then the page", n_notified, 2 );
    check( "  OPEN_COVERPAGE", SHORT2FROMMP( MPFROMLONG( notified[0] ) ), OPEN_COVERPAGE );
    check( "    with the help window", notified_window[0] == window, TRUE );
    check( "  OPEN_PAGE", SHORT2FROMMP( MPFROMLONG( notified[1] ) ), OPEN_PAGE );
    check( "    with the page's window", notified_window[1] == view, TRUE );
    check( "HM_QUERY_DDF_DATA for both places", n_asked == 2 && asked[0] == PLACE_ALL && asked[1] == PLACE_COUNT, TRUE );
    check( "  HM_QUERY above the window tells the instance", wrong_instance, 0 );
    check( "  every Ddf call", calls_failed, 0 );
    check_page( view );
    check( "HM_CONTROL for each push button", n_offered, 6 );
    check( "  the program's own", offered[5], BUTTON_MORE );

    /* Made anew. */
    forget();
    check( "HM_INVALIDATE_DDF_DATA for one place",
           LONGFROMMR( WinSendMsg( view, HM_INVALIDATE_DDF_DATA, MPFROMLONG( 1 ), MPFROMP( &second ) ) ), 0 );
    check( "  asks for that one", n_asked == 1 && asked[0] == PLACE_COUNT, TRUE );
    check( "HM_INVALIDATE_DDF_DATA for all", LONGFROMMR( WinSendMsg( view, HM_INVALIDATE_DDF_DATA, 0, 0 ) ), 0 );
    check( "  asks for both", n_asked == 3 && asked[1] == PLACE_ALL && asked[2] == PLACE_COUNT, TRUE );

    /* The communication object. */
    check( "HM_SET_OBJCOM_WINDOW: none before", LONGFROMMR( WinSendMsg( help, HM_SET_OBJCOM_WINDOW, MPFROMHWND( object ), 0 ) ), 0 );
    check( "  HM_QUERY tells it", ask( HMQW_OBJCOM_WINDOW, 0 ) == object, TRUE );
    WinSendMsg( view, HM_INVALIDATE_DDF_DATA, 0, 0 );
    check( "  it makes the texts", object_asked, 2 );
    check( "  the window before it", LONGFROMMR( WinSendMsg( help, HM_SET_OBJCOM_WINDOW, 0, 0 ) ), (LONG)object );

    check( "HM_UPDATE_OBJCOM_WINDOW_CHAIN arrives as it was sent",
           LONGFROMMR( WinSendMsg( object, HM_UPDATE_OBJCOM_WINDOW_CHAIN, MPFROMHWND( client ), MPFROMHWND( frame ) ) ), 7 );

    check( "HM_SET_USERDATA", LONGFROMMR( WinSendMsg( help, HM_SET_USERDATA, 0, MPFROMLONG( 4711 ) ) ), TRUE );
    check( "  HM_QUERY tells them", ask( HMQW_USERDATA, 0 ), 4711 );

    /* Another page, without the program's push button. */
    forget();
    keep_controls = TRUE;
    check( "another panel", show( PANEL_PLAIN ), 0 );
    check( "  SWAP_PAGE alone", n_notified == 1 && SHORT2FROMMP( MPFROMLONG( notified[0] ) ) == SWAP_PAGE, TRUE );
    check( "  nothing to make", n_asked, 0 );
    check( "  the push button kept out is not there", button( window, "~More" ) == NULLHANDLE, TRUE );
    keep_controls = FALSE;
    show( PANEL_OTHER );
    forget();
    show( PANEL_LIVE );
    more = button( window, "~More" );
    check( "the push button is back", more != NULLHANDLE, TRUE );
    forget();
    press( more );
    check( "CONTROL_SELECTED: pressed", n_notified == 1 ? notified[0] : 0, (long)( BUTTON_MORE | (ULONG)CONTROL_SELECTED << 16 ) );
    forget();
    press( button( window, "~Previous" ) );
    check( "Previous: told first, then done", n_notified == 2 && SHORT1FROMMP( MPFROMLONG( notified[0] ) ) == CTRL_PREVIOUS_ID
           && SHORT2FROMMP( MPFROMLONG( notified[1] ) ) == SWAP_PAGE, TRUE );

    /* The program's own menu bar. */
    WinSendMsg( window, WM_COMMAND, MPFROMSHORT( IDM_OWN ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    check( "HM_ACTIONBAR_COMMAND", bar_command, IDM_OWN );
    WinSendMsg( window, WM_COMMAND, MPFROMSHORT( IDM_HELP_TUTOR ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    check( "HM_TUTORIAL", tutor_count, 1 );
    check( "  with its name", strcmp( tutor, TUTORIAL ), 0 );
    check( "  HM_ACTIONBAR_COMMAND for the program's own alone", bar_count, 1 );
}

int main( int argc, char *argv[] )
{
    HMQ   hmq;
    QMSG  qmsg;
    HWND  object;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    BOOL  is_look = argc > 1 && strcmp( argv[1], "look" ) == 0;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "DdfClient", client_proc, CS_SIZEREDRAW, 0 );
    WinRegisterClass( hab, "DdfObject", object_proc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "DdfClient", "pm_ddf_test", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 20, 20, 300, 200, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    object = WinCreateWindow( HWND_OBJECT, "DdfObject", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_BOTTOM, 1, NULL, NULL );
    if( !is_look ) check( "the help library is written", write_library(), TRUE ); else write_library();
    help = make_help();
    WinAssociateHelpInstance( help, frame );
    if( is_look ) {
        show( PANEL_LIVE );
        while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    } else {
        run_checks( object );
        /* The key of the program's own table: F7 from the script. */
        bar_command = 0;
        printf( "(waiting for F7)\n" );
        fflush( stdout );
        while( bar_command == 0 && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
        check( "F7 of the program's own keys", bar_command, IDM_OWN );
        printf( "pm_ddf_test: done %d/%d\n", passed, total );
    }
    WinDestroyHelpInstance( help );
    WinDestroyWindow( object );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    DosDelete( LIBRARY );
    return( passed == total ? 0 : 1 );
}
