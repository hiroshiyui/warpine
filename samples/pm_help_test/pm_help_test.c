/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_help_test.c - context-sensitive help through help tables (ADR-0143
 * addendum): a help instance with an RT_HELPTABLE resource and Warpine's
 * WPHELP.HLP, associated with the frame.
 *
 *   - WM_HELP reaching the frame with the entry field focused shows the
 *     frame's subtable panel for it; a menu item's help (CMDSRC_MENU) the
 *     panel for the item
 *   - the client made the active window (HM_SET_ACTIVE_WINDOW): its own
 *     help-table entry; a field it lacks brings HM_HELPSUBITEM_NOT_FOUND
 *     (FALSE: its extended help, none defined: HM_EXT_HELP_UNDEFINED)
 *   - HM_EXT_HELP, HM_KEYS_HELP (HM_QUERY_KEYS_HELP's panel),
 *     HM_HELP_CONTENTS, HM_HELP_INDEX
 *   - a message box's Help: the HK_HELP hook with HLPM_WINDOW and its id,
 *     then its item in the active window's subtable
 *
 * The panel shown is read back as the help window's title: the window
 * that has the focus after help is shown is its text, whose parent is
 * the help window. Each check is written to stdout:
 *
 *   pm_help_test: <name>: ok
 *   pm_help_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_help_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINHELP
#define INCL_WINHOOKS
#define INCL_WINDIALOGS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_help_test.h"

#ifndef HLPM_FRAME
#define HLPM_FRAME  (-1)   /* PM Reference, HM_HELPSUBITEM_NOT_FOUND */
#define HLPM_WINDOW (-2)
#endif

static int  passed, total;
static HWND entry, button;
static ULONG notfound_mp1, notfound_mp2, undefined_count;
static BOOL handle_notfound;
static ULONG hook_mode, hook_topic, hook_sub, hook_calls;

/* An HK_HELP hook: notes its arguments and leaves the request to the
 * Help Manager. */
static BOOL EXPENTRY help_hook( HAB hab, ULONG mode, ULONG topic, ULONG sub, PRECTL pos )
{
    (void)hab; (void)pos;
    hook_mode = mode;
    hook_topic = topic;
    hook_sub = sub;
    hook_calls++;
    return( FALSE );
}

static void check( const char *what, long got, long want )
{
    total++;
    if( got == want ) {
        passed++;
        printf( "pm_help_test: %s: ok\n", what );
    } else {
        printf( "pm_help_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
    fflush( stdout );
}

/* The title of the help window now showing ("" when none). */
static const char *help_title( void )
{
    static char title[64];
    HWND text = WinQueryFocus( HWND_DESKTOP );
    title[0] = '\0';
    if( text != NULLHANDLE ) {
        WinQueryWindowText( WinQueryWindow( text, QW_PARENT ), sizeof( title ), title );
    }
    return( title );
}

static void check_title( const char *what, const char *want )
{
    const char *got = help_title();
    total++;
    if( strcmp( got, want ) == 0 ) {
        passed++;
        printf( "pm_help_test: %s: ok\n", what );
    } else {
        printf( "pm_help_test: %s: FAIL got \"%s\" want \"%s\"\n", what, got, want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case HM_HELPSUBITEM_NOT_FOUND:
        notfound_mp1 = (ULONG)mp1;
        notfound_mp2 = (ULONG)mp2;
        return( (MRESULT)handle_notfound );
    case HM_EXT_HELP_UNDEFINED:
        undefined_count++;
        return( 0 );
    case HM_QUERY_KEYS_HELP:
        return( (MRESULT)PANEL_PROGRAM );
    case WM_PAINT: {
        HPS ps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinEndPaint( ps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static void run_checks( HAB hab, HWND frame, HWND client )
{
    HELPINIT hinit;
    HWND     help;

    memset( &hinit, 0, sizeof( hinit ) );
    hinit.cb = sizeof( HELPINIT );
    hinit.phtHelpTable = (PHELPTABLE)MAKELONG( HELP_TABLE, 0xFFFF );
    hinit.pszHelpWindowTitle = "Help Test";
    hinit.pszHelpLibraryName = "WPHELP.HLP";
    help = WinCreateHelpInstance( hab, &hinit );
    check( "WinCreateHelpInstance", help != NULLHANDLE, TRUE );
    check( "WinAssociateHelpInstance", WinAssociateHelpInstance( help, frame ), TRUE );

    /* The frame is the active window: its entry, the focus window's item. */
    WinSetFocus( HWND_DESKTOP, entry );
    WinSendMsg( client, WM_HELP, MPFROMSHORT( 0 ), MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    check_title( "help for the entry field: its subtable panel", "Folders" );
    WinSetFocus( HWND_DESKTOP, entry );
    WinSendMsg( client, WM_HELP, MPFROMSHORT( ID_MENU_ITEM ), MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
    check_title( "help for a menu item: its panel", "Programs" );
    check( "HM_EXT_HELP: the frame's extended panel",
           (LONG)WinSendMsg( help, HM_EXT_HELP, 0, 0 ), 0 );
    check_title( "-> Data files", "Data files" );

    /* The client active: its entry; the button is not in its subtable. */
    check( "HM_SET_ACTIVE_WINDOW(client)",
           (LONG)WinSendMsg( help, HM_SET_ACTIVE_WINDOW, MPFROMHWND( client ), MPFROMHWND( client ) ), 0 );
    WinSetFocus( HWND_DESKTOP, entry );
    WinSendMsg( client, WM_HELP, 0, MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    check_title( "the client's subtable (SUBITEMSIZE 3)", "Desktop" );
    WinSetFocus( HWND_DESKTOP, button );
    handle_notfound = TRUE;
    WinSendMsg( client, WM_HELP, 0, MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    check( "HM_HELPSUBITEM_NOT_FOUND: the frame context", (LONG)(SHORT)SHORT1FROMMP( (MPARAM)notfound_mp1 ), HLPM_FRAME );
    check( "-> the frame's id and the field's", (LONG)notfound_mp2, MAKELONG( ID_MAIN, ID_BUTTON ) );
    check( "-> TRUE: no extended help", (LONG)undefined_count, 0 );
    WinSetFocus( HWND_DESKTOP, button );
    handle_notfound = FALSE;
    WinSendMsg( client, WM_HELP, 0, MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    check( "-> FALSE: extended help, none defined: HM_EXT_HELP_UNDEFINED", (LONG)undefined_count, 1 );

    /* Keys help, contents, index. */
    check( "HM_KEYS_HELP", (LONG)WinSendMsg( help, HM_KEYS_HELP, 0, 0 ), 0 );
    check_title( "-> HM_QUERY_KEYS_HELP's panel", "Programs" );
    check( "HM_HELP_CONTENTS", (LONG)WinSendMsg( help, HM_HELP_CONTENTS, 0, 0 ), 0 );
    check_title( "-> the contents", "Contents" );
    check( "HM_HELP_INDEX: no index", (LONG)WinSendMsg( help, HM_HELP_INDEX, 0, 0 ), HMERR_INDEX_NOT_FOUND );

    /* A message box's Help: the hook with its id, then its subtable item
     * (the client is still the active window). */
    {
        struct { MB2INFO info; MB2D more; } mb;
        HWND box;
        memset( &mb, 0, sizeof( mb ) );
        mb.info.cb = sizeof( mb );
        mb.info.flStyle = MB_NONMODAL | MB_MOVEABLE;
        mb.info.cButtons = 1;
        strcpy( mb.info.mb2d[0].achText, "~OK" );
        mb.info.mb2d[0].idButton = 1;
        WinSetHook( hab, HMQ_CURRENT, HK_HELP, (PFN)help_hook, NULLHANDLE );
        box = (HWND)WinMessageBox2( HWND_DESKTOP, frame, "Text", "Box", ID_MSGBOX, &mb.info );
        check( "a non-modal message box", box != NULLHANDLE, TRUE );
        WinSendMsg( box, WM_HELP, 0, MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
        check( "its Help calls the HK_HELP hook", (LONG)hook_calls, 1 );
        check( "-> HLPM_WINDOW, the box's id", hook_mode == (ULONG)HLPM_WINDOW && hook_topic == ID_MSGBOX && hook_sub == ID_MSGBOX, TRUE );
        check_title( "-> then the box's subtable panel", "Folders" );
        WinReleaseHook( hab, HMQ_CURRENT, HK_HELP, (PFN)help_hook, NULLHANDLE );
        WinDestroyWindow( box );
    }

    check( "WinDestroyHelpInstance", WinDestroyHelpInstance( help ), TRUE );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND  frame, client;
    QMSG  qmsg;

    WinRegisterClass( hab, "HelpTest", client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "HelpTest", "Help test",
                                0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 40, 400, 240, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    entry = WinCreateWindow( client, WC_ENTRYFIELD, "text", WS_VISIBLE | ES_MARGIN,
                             10, 150, 200, 24, client, HWND_TOP, ID_ENTRY, NULL, NULL );
    button = WinCreateWindow( client, WC_BUTTON, "Button", WS_VISIBLE | BS_PUSHBUTTON,
                              10, 100, 100, 30, client, HWND_TOP, ID_BUTTON, NULL, NULL );
    run_checks( hab, frame, client );
    printf( "pm_help_test: done %d/%d\n", passed, total );
    fflush( stdout );
    WinPostMsg( frame, WM_QUIT, 0, 0 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}
