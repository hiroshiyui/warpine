/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_frame_state_test.c - frame states under Warpine (round seven P2)
 *
 * Checks, through the API, with frames A and B and a modeless dialog D:
 *
 *   - WinSetWindowPos minimizes, maximizes and restores the dialog: its
 *     procedure gets WM_MINMAXFRAME first and WM_SIZE after, and the
 *     restore position comes back;
 *   - QWS_FLAGS: FF_ACTIVE | FF_SELECTED for the active frame,
 *     FF_DIALOGBOX for the dialog, FF_OWNERDISABLED while its owner,
 *     a sibling, is disabled;
 *   - WinSetActiveWindow refuses a disabled frame, and activates a
 *     minimized one, which takes the focus itself;
 *   - WinSetMultWindowPos asks the client with WM_MINMAXFRAME before
 *     maximizing: TRUE keeps the frame as it is, FALSE lets it change;
 *   - a frame subclassed for one more control places it with SWP_ZORDER
 *     in WM_FORMATFRAME: on top of the frame's controls, then at their
 *     bottom.
 *
 * Each check is written to stdout:
 *
 *   pm_frame_state_test: <name>: ok
 *   pm_frame_state_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_frame_state_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_frame_state_test.h"

#ifndef QWS_FLAGS
#define QWS_FLAGS 0x0008
#endif
#ifndef FF_ACTIVE
#define FF_ACTIVE        0x0002
#define FF_OWNERDISABLED 0x0020
#define FF_SELECTED      0x0040
#endif
#ifndef FF_DIALOGBOX
#define FF_DIALOGBOX     0x0100
#endif

#define WM_CHECK_ZORDER  (WM_USER + 1)
#define WM_CHECK_BOTTOM  (WM_USER + 2)
#define ID_EXTRA         200

static HAB   hab;
static HWND  frame_a, client_a, frame_b, client_b, dlg, extra;
static PFNWP old_frame_proc;
static int   n_checks = 0, n_passed = 0;
static int   dlg_minmax = 0, dlg_sizes = 0, a_minmax = 0;
static BOOL  refuse_minmax = FALSE;
static HWND  extra_behind = HWND_TOP;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, long got, long want )
{
    char line[200];
    if( got == want ) {
        sprintf( line, "pm_frame_state_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_frame_state_test: %s: FAIL got %ld want %ld\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static ULONG style_of( HWND hwnd )
{
    return WinQueryWindowULong( hwnd, QWL_STYLE );
}

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_MINMAXFRAME: dlg_minmax++; return (MRESULT)FALSE;
    case WM_SIZE:        dlg_sizes++;  break;
    case WM_COMMAND:     return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_MINMAXFRAME:
        a_minmax++;
        return (MRESULT)refuse_minmax;
    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    case WM_CHECK_ZORDER:
        check( "the dialog was told of its sizes (WM_SIZE, posted)", dlg_sizes >= 3, 1 );
        check( "SWP_ZORDER from WM_FORMATFRAME: the extra control on top",
               (long)WinQueryWindow( frame_a, QW_TOP ), (long)extra );
        extra_behind = HWND_BOTTOM;
        WinSetWindowPos( frame_a, 0, 0, 0, 320, 210, SWP_SIZE );
        WinPostMsg( hwnd, WM_CHECK_BOTTOM, 0, 0 );
        return 0;
    case WM_CHECK_BOTTOM: {
        char line[64];
        static int tries = 0;
        if( WinQueryWindow( frame_a, QW_BOTTOM ) != extra && ++tries < 20 ) {
            WinPostMsg( hwnd, WM_CHECK_BOTTOM, 0, 0 );
            return 0;
        }
        check( "  then at the bottom", (long)WinQueryWindow( frame_a, QW_BOTTOM ), (long)extra );
        sprintf( line, "pm_frame_state_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* Frame A's subclass: one more control, placed with SWP_ZORDER. */
static MRESULT EXPENTRY FrameProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_QUERYFRAMECTLCOUNT ) {
        return (MRESULT)( SHORT1FROMMR( old_frame_proc( hwnd, msg, mp1, mp2 ) ) + 1 );
    }
    if( msg == WM_FORMATFRAME ) {
        PSWP  swp = (PSWP)mp1;
        ULONG n = SHORT1FROMMR( old_frame_proc( hwnd, msg, mp1, mp2 ) );
        memset( &swp[n], 0, sizeof( SWP ) );
        swp[n].fl = SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ZORDER;
        swp[n].x = 4; swp[n].y = 4; swp[n].cx = 60; swp[n].cy = 16;
        swp[n].hwndInsertBehind = extra_behind;
        swp[n].hwnd = extra;
        return (MRESULT)( n + 1 );
    }
    return old_frame_proc( hwnd, msg, mp1, mp2 );
}

static HWND make_frame( const char *title, int x, HWND *client )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_MAXBUTTON | FCF_SIZEBORDER;
    HWND f = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "FsTest", title, 0, NULLHANDLE, 0, client );
    WinSetWindowPos( f, HWND_TOP, x, 200, 300, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    return f;
}

static void dialog_checks( void )
{
    SWP swp;
    WinSetWindowPos( dlg, 0, 0, 0, 0, 0, SWP_MINIMIZE );
    check( "a dialog minimizes", ( style_of( dlg ) & WS_MINIMIZED ) != 0, 1 );
    check( "  its procedure asked first (WM_MINMAXFRAME)", dlg_minmax, 1 );
    WinSetWindowPos( dlg, 0, 0, 0, 0, 0, SWP_MAXIMIZE );
    check( "a dialog maximizes", ( style_of( dlg ) & WS_MAXIMIZED ) != 0, 1 );
    WinSetWindowPos( dlg, 0, 0, 0, 0, 0, SWP_RESTORE );
    WinQueryWindowPos( dlg, &swp );
    check( "a dialog restores", ( style_of( dlg ) & ( WS_MINIMIZED | WS_MAXIMIZED ) ) != 0, 0 );
    check( "  to where it was", swp.x == WinQueryWindowUShort( dlg, QWS_XRESTORE ), 1 );
}

static void flag_checks( void )
{
    WinSetActiveWindow( HWND_DESKTOP, frame_a );
    check( "QWS_FLAGS of the active frame", WinQueryWindowUShort( frame_a, QWS_FLAGS ) & ( FF_ACTIVE | FF_SELECTED ),
           FF_ACTIVE | FF_SELECTED );
    check( "QWS_FLAGS of an inactive frame", WinQueryWindowUShort( frame_b, QWS_FLAGS ) & FF_ACTIVE, 0 );
    check( "QWS_FLAGS of a dialog", WinQueryWindowUShort( dlg, QWS_FLAGS ) & FF_DIALOGBOX, FF_DIALOGBOX );
    WinEnableWindow( frame_b, FALSE );
    check( "  FF_OWNERDISABLED with its owner disabled", WinQueryWindowUShort( dlg, QWS_FLAGS ) & FF_OWNERDISABLED,
           FF_OWNERDISABLED );
}

static void activation_checks( void )
{
    /* frame_b is disabled (flag_checks). */
    check( "WinSetActiveWindow refuses a disabled frame", WinSetActiveWindow( HWND_DESKTOP, frame_b ), 0 );
    check( "  the active window stays", (long)WinQueryActiveWindow( HWND_DESKTOP ), (long)frame_a );
    WinEnableWindow( frame_b, TRUE );
    WinSetWindowPos( frame_b, 0, 0, 0, 0, 0, SWP_MINIMIZE );
    check( "WinSetActiveWindow activates a minimized frame", WinSetActiveWindow( HWND_DESKTOP, frame_b ), 1 );
    check( "  which is active", (long)WinQueryActiveWindow( HWND_DESKTOP ), (long)frame_b );
    check( "  and has the focus itself", (long)WinQueryFocus( HWND_DESKTOP ), (long)frame_b );
    WinSetWindowPos( frame_b, 0, 0, 0, 0, 0, SWP_RESTORE );
}

static void mult_checks( void )
{
    SWP swp;
    memset( &swp, 0, sizeof( swp ) );
    swp.hwnd = frame_a;
    swp.fl = SWP_MAXIMIZE;
    refuse_minmax = TRUE;
    a_minmax = 0;
    check( "WinSetMultWindowPos(SWP_MAXIMIZE)", WinSetMultWindowPos( hab, &swp, 1 ), 1 );
    check( "  asks the client (WM_MINMAXFRAME)", a_minmax, 1 );
    check( "  whose TRUE keeps the frame", ( style_of( frame_a ) & WS_MAXIMIZED ) != 0, 0 );
    refuse_minmax = FALSE;
    WinSetMultWindowPos( hab, &swp, 1 );
    check( "  whose FALSE lets it maximize", ( style_of( frame_a ) & WS_MAXIMIZED ) != 0, 1 );
    swp.fl = SWP_RESTORE;
    WinSetMultWindowPos( hab, &swp, 1 );
    check( "  and restore", ( style_of( frame_a ) & WS_MAXIMIZED ) != 0, 0 );
}

int main( void )
{
    HMQ  hmq;
    QMSG qmsg;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "FsTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame_b = make_frame( "Frame B", 360, &client_b );
    frame_a = make_frame( "Frame A", 40, &client_a );
    dlg = WinLoadDlg( HWND_DESKTOP, frame_b, DlgProc, NULLHANDLE, ID_DLG, NULL );
    WinShowWindow( dlg, TRUE );

    dialog_checks();
    flag_checks();
    activation_checks();
    mult_checks();

    /* The extra control, then the subclass that places it. */
    extra = WinCreateWindow( frame_a, WC_STATIC, "extra", SS_TEXT | DT_LEFT, 0, 0, 0, 0,
                             frame_a, HWND_BOTTOM, ID_EXTRA, NULL, NULL );
    WinSetWindowPos( extra, HWND_BOTTOM, 0, 0, 0, 0, SWP_ZORDER );
    check( "the extra control starts at the bottom", (long)WinQueryWindow( frame_a, QW_BOTTOM ), (long)extra );
    old_frame_proc = WinSubclassWindow( frame_a, FrameProc );
    /* A new size lays the frame out: WM_FORMATFRAME. The extra control,
     * made at the bottom, goes on top. */
    WinSetWindowPos( frame_a, 0, 0, 0, 310, 205, SWP_SIZE );
    WinPostMsg( client_a, WM_CHECK_ZORDER, 0, 0 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( dlg );
    WinDestroyWindow( frame_a );
    WinDestroyWindow( frame_b );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
