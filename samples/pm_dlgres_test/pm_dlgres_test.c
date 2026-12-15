/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_dlgres_test.c - a dialog's pictures come from its module (Warpine)
 *
 * The program and DLGRES.DLL hold the same dialog, whose SS_BITMAP
 * control names bitmap ID_PICTURE without a size, and each its own bitmap
 * of that id: 8 x 8 in the program, 16 x 4 in the DLL. The control takes
 * its picture's size when it is first drawn, so the dialog loaded from the
 * DLL (WinLoadDlg with its module handle) finds its control 16 x 4, and
 * the program's 8 x 8.
 *   pm_dlgres_test: <name>: ok
 *   pm_dlgres_test: <name>: FAIL got <value> want <value>
 * followed by "pm_dlgres_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOSMODULEMGR
#include <os2.h>
#include <string.h>
#include "pm_dlgres_test.h"

#define PREFIX "pm_dlgres_test: "

static int n_checks = 0;
static int n_passed = 0;

static char *append_str( char *p, const char *s )
{
    while( *s ) *p++ = *s++;
    *p = '\0';
    return p;
}

static char *append_long( char *p, LONG n )
{
    char  tmp[12];
    int   i = 0;
    ULONG u = n < 0 ? (ULONG)-n : (ULONG)n;
    if( n < 0 ) *p++ = '-';
    do { tmp[i++] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    while( i ) *p++ = tmp[--i];
    *p = '\0';
    return p;
}

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, LONG got, LONG want )
{
    char  line[200], *p;
    p = append_str( line, PREFIX );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        p = append_long( p, want );
        append_str( p, "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* Load dialog ID_DLG from module hmod, let it be drawn, and give its
 * control's size as cx * 1000 + cy (0 without the dialog or control). */
static LONG picture_size( HAB hab, HMODULE hmod )
{
    HWND dlg, pic;
    QMSG qmsg;
    SWP  swp;
    int  i;
    LONG size = 0;

    dlg = WinLoadDlg( HWND_DESKTOP, HWND_DESKTOP, WinDefDlgProc, hmod, ID_DLG, NULL );
    if( dlg == NULLHANDLE ) return 0;
    WinUpdateWindow( dlg );
    for( i = 0; i < 64 && WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ); i++ )
        WinDispatchMsg( hab, &qmsg );
    pic = WinWindowFromID( dlg, ID_PIC );
    if( pic == NULLHANDLE ) size = -1;
    if( pic != NULLHANDLE && WinQueryWindowPos( pic, &swp ) )
        size = swp.cx * 1000 + swp.cy;
    WinDestroyWindow( dlg );
    return size;
}

int main( void )
{
    HAB     hab = WinInitialize( 0 );
    HMQ     hmq = WinCreateMsgQueue( hab, 0 );
    HMODULE hmod = NULLHANDLE;
    UCHAR   failed[64];
    APIRET  rc;
    char    line[64];

    rc = DosLoadModule( failed, sizeof( failed ), "DLGRES", &hmod );
    check( "DosLoadModule DLGRES", (LONG)rc, 0 );
    check( "the program's dialog: its control takes the program's 8 x 8 bitmap",
           picture_size( hab, NULLHANDLE ), 8 * 1000 + 8 );
    if( rc == 0 )
        check( "the DLL's dialog: its control takes the DLL's 16 x 4 bitmap",
               picture_size( hab, hmod ), 16 * 1000 + 4 );
    append_str( append_long( append_str( append_long( append_str( line, PREFIX "done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    if( hmod ) DosFreeModule( hmod );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
