/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * recovery.c - the desktop's archives at WPSHELL /DESKTOP's start (round
 * eight S7): the recovery choices, when the Desktop's Archive page asks
 * for them, then a new archive, when it asks for that. Both happen before
 * the Shell reads the profiles (its colours, its objects), so a restored
 * profile is the one the session starts with. The archives themselves are
 * WPSCLS.DLL's (sdk/wps/wparchive.c).
 *
 * The window lists the current files and each archive kept, the current
 * ones selected; Enter (or OK) starts with the selected, Esc with the
 * current ones, and so does the end of the wait the page sets. Its form is
 * Warpine's own (doc/unverified.md): OS/2 showed its recovery choices as a
 * text screen before the desktop started.
 */
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "recovery.h"
#include "../common/texts.h"

/* WPSCLS.DLL's (wpsint.h). */
#define WRP_WPS_ARCHIVES     3
#define WRP_WPS_ARCHIVE_WHEN 32
extern void  wrp_wps_archive_settings( BOOL *create, BOOL *recovery, ULONG *timeout );
extern ULONG wrp_wps_archive_now( void );
extern ULONG wrp_wps_archive_list( char when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN] );
extern ULONG wrp_wps_restore_archive( ULONG n );

#define RECOVERY_CLASS "WrpRecoveryChoices"
#define RECOVERY_CX    360
#define RECOVERY_CY    200
#define ID_TEXT        1
#define ID_LIST        2
#define ID_OK          3
#define TICK_TIMER     1
#define TICK_MS        1000
#define MARGIN         8
#define ROW_CY         24
#define TEXT_CY        20

/* The window's state: the seconds left, and the choice (-1 while it is
 * open; 0 the current files, n archive n). */
static ULONG left;
static LONG  chosen = -1;

static void show_left( HWND client )
{
    char text[128];
    snprintf( text, sizeof( text ), T( STARTS_IN ), (unsigned long)left );
    WinSetDlgItemText( client, ID_TEXT, text );
}

static void choose( HWND client, LONG n )
{
    chosen = n < 0 ? 0 : n;
    WinStopTimer( WinQueryAnchorBlock( client ), client, TICK_TIMER );
}

static MRESULT EXPENTRY recovery_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) != TICK_TIMER ) break;
        if( left ) left--;
        show_left( hwnd );
        /* Out of time: the current files. */
        if( !left ) choose( hwnd, 0 );
        return( 0 );
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_LIST && SHORT2FROMMP( mp1 ) == LN_ENTER )
            choose( hwnd, SHORT1FROMMR( WinSendDlgItemMsg( hwnd, ID_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) ) );
        return( 0 );
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == ID_OK )
            choose( hwnd, SHORT1FROMMR( WinSendDlgItemMsg( hwnd, ID_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) ) );
        return( 0 );
    case WM_CHAR:
        if( ( SHORT1FROMMP( mp1 ) & KC_VIRTUALKEY ) && !( SHORT1FROMMP( mp1 ) & KC_KEYUP ) && SHORT2FROMMP( mp2 ) == VK_ESC ) {
            choose( hwnd, 0 );
            return( (MRESULT)TRUE );
        }
        break;
    case WM_CLOSE:
        choose( hwnd, 0 );
        return( 0 );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The recovery choices shown: 0 for the current files, n for archive n. */
static LONG ask( HAB hab, char when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN], ULONG n, ULONG timeout )
{
    ULONG style = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER;
    LONG  cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), cy = WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN );
    HWND  frame, client, list;
    QMSG  qmsg;
    ULONG i;
    char  line[128];
    WinRegisterClass( hab, RECOVERY_CLASS, recovery_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &style, RECOVERY_CLASS, T( RECOVERY ), 0, NULLHANDLE, 0, &client );
    if( !frame ) return( 0 );
    WinSetWindowPos( frame, HWND_TOP, ( cx - RECOVERY_CX ) / 2, ( cy - RECOVERY_CY ) / 2, RECOVERY_CX, RECOVERY_CY,
                     SWP_SIZE | SWP_MOVE );
    WinCreateWindow( client, WC_STATIC, "", WS_VISIBLE | SS_TEXT | DT_LEFT | DT_VCENTER, MARGIN,
                     RECOVERY_CY - 3 * TEXT_CY - MARGIN, RECOVERY_CX - 2 * MARGIN, TEXT_CY, client, HWND_TOP, ID_TEXT, NULL, NULL );
    list = WinCreateWindow( client, WC_LISTBOX, "", WS_VISIBLE, MARGIN, ROW_CY + 2 * MARGIN, RECOVERY_CX - 2 * MARGIN,
                            RECOVERY_CY - 4 * TEXT_CY - ROW_CY - 2 * MARGIN, client, HWND_TOP, ID_LIST, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, T( OK ), WS_VISIBLE | BS_PUSHBUTTON | BS_DEFAULT, MARGIN, MARGIN, 80, ROW_CY, client,
                     HWND_TOP, ID_OK, NULL, NULL );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( T( CURRENT_FILES ) ) );
    for( i = 0; i < n; i++ ) {
        snprintf( line, sizeof( line ), T( ARCHIVE ), (unsigned long)( i + 1 ), when[i] );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
    WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
    left = timeout;
    chosen = -1;
    show_left( client );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, 0, 0, SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    WinSetFocus( HWND_DESKTOP, list );
    WinStartTimer( hab, client, TICK_TIMER, TICK_MS );
    while( chosen < 0 && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    return( chosen < 0 ? 0 : chosen );
}

const char *recovery_start( HAB hab )
{
    static char done[96];
    char        when[WRP_WPS_ARCHIVES][WRP_WPS_ARCHIVE_WHEN];
    BOOL        create, recovery;
    ULONG       timeout, n;
    LONG        pick = 0;
    APIRET      rc;
    snprintf( done, sizeof( done ), "no recovery choices" );
    wrp_wps_archive_settings( &create, &recovery, &timeout );
    if( recovery && ( n = wrp_wps_archive_list( when ) ) > 0 ) {
        pick = timeout ? ask( hab, when, n, timeout ) : 0;
        if( pick > 0 ) {
            rc = wrp_wps_restore_archive( (ULONG)pick );
            snprintf( done, sizeof( done ), "archive %ld restored (%lu)", (long)pick, (unsigned long)rc );
        } else {
            snprintf( done, sizeof( done ), "the current files kept" );
        }
        /* The restored profile's own settings decide what follows. */
        wrp_wps_archive_settings( &create, &recovery, &timeout );
    }
    if( create ) {
        size_t used = strlen( done );
        rc = wrp_wps_archive_now();
        snprintf( done + used, sizeof( done ) - used, ", archived (%lu)", (unsigned long)rc );
    }
    return( done );
}
