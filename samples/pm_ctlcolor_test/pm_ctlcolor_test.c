/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_ctlcolor_test.c - the colours of controls (ADR-0249): what
 * WinSetControlColors sets for a type of control, for the application or
 * globally, WinQueryControlColors tells and the controls are drawn in, and
 * WM_CTLCOLORCHANGE, which every window hears, another program's change of
 * the global colours too (a copy of this program makes one).
 *
 * Each check is written to stdout as "pm_ctlcolor_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by "pm_ctlcolor_test:
 * done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#ifdef __WATCOMC__
/* Open Watcom's header has the constants, its import library not the calls. */
typedef struct _CTLCOLOR { LONG clrIndex; LONG clrValue; } CTLCOLOR, *PCTLCOLOR;
typedef LONG APIENTRY COLORCALL( HWND, LONG, ULONG, ULONG, PCTLCOLOR );
static COLORCALL *WinQueryControlColors, *WinSetControlColors;
#endif

#define CHILD "set"      /* the argument of the copy that sets a global colour */

#define GREEN 0x0000FF00L
#define RED   0x00FF0000L
#define BLUE  0x000000FFL

static HWND client, field, field2;
static int  n_checks, n_passed, heard;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_ctlcolor_test: %s: ok\n", name );
    } else {
        printf( "pm_ctlcolor_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return 0;
    }
    if( msg == WM_CTLCOLORCHANGE && mp1 == 0 && mp2 == 0 ) heard++;
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* The colour in the middle of field `hwnd`, which is empty. */
static LONG pel( HWND hwnd )
{
    POINTL ptl;
    LONG   colour;
    HPS    hps;

    WinUpdateWindow( hwnd );
    hps = WinGetPS( hwnd );
    GpiCreateLogColorTable( hps, LCOL_RESET, LCOLF_RGB, 0, 0, NULL );
    ptl.x = 60;
    ptl.y = 15;
    colour = GpiQueryPel( hps, &ptl );
    WinReleasePS( hps );
    return colour;
}

static LONG set( HWND hwnd, ULONG flags, LONG index, LONG value )
{
    CTLCOLOR color;
    color.clrIndex = index;
    color.clrValue = value;
    return WinSetControlColors( hwnd, CCT_ENTRYFIELD, flags, 1, &color );
}

static LONG query( HWND hwnd, ULONG flags, LONG index )
{
    CTLCOLOR color;
    color.clrIndex = index;
    color.clrValue = 0;
    if( WinQueryControlColors( hwnd, CCT_ENTRYFIELD, flags, 1, &color ) != 1 ) return -1;
    return color.clrValue;
}

static void asked( void )
{
    CTLCOLOR all[20];
    LONG     n = WinQueryControlColors( HWND_DESKTOP, CCT_PUSHBUTTON, CCF_COUNTCOLORS, 0, NULL );

    equal( "a push button uses seven colours", n, 7 );
    memset( all, 0, sizeof( all ) );
    equal( "CCF_ALLCOLORS gives them all", WinQueryControlColors( HWND_DESKTOP, CCT_PUSHBUTTON, CCF_ALLCOLORS | CCF_APPLICATION, 20, all ), 7 );
    equal( "the first is its background", all[0].clrIndex, CCI_BACKGROUND );
    equal( "a system colour", all[0].clrValue, SYSCLR_BUTTONMIDDLE );
    equal( "a colour the type does not use", query( HWND_DESKTOP, 0, CCI_PAGEBACKGROUND ), CCV_NOTFOUND );
}

static void changed( void )
{
    LONG white = pel( field );

    heard = 0;
    equal( "WinSetControlColors, global", set( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND, GREEN ), TRUE );
    equal( "WM_CTLCOLORCHANGE before it returned", heard, 1 );
    equal( "the field is drawn in it", pel( field ), GREEN );
    equal( "the application's goes first", set( HWND_DESKTOP, CCF_APPLICATION, CCI_BACKGROUND, BLUE ), TRUE );
    equal( "and is heard of too", heard, 2 );
    equal( "the field is blue", pel( field ), BLUE );
    equal( "one field's own", set( field, 0, CCI_BACKGROUND, RED ), TRUE );
    equal( "is a presentation parameter: not heard of", heard, 2 );
    equal( "that field is red", pel( field ), RED );
    equal( "the other is not", pel( field2 ), BLUE );
    equal( "asked for the field", query( field, 0, CCI_BACKGROUND ), RED );
    equal( "for the application", query( HWND_DESKTOP, CCF_APPLICATION, CCI_BACKGROUND ), BLUE );
    equal( "globally", query( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND ), GREEN );
    equal( "CCV_IGNORE", set( HWND_DESKTOP, CCF_APPLICATION, CCI_BACKGROUND, CCV_IGNORE ), TRUE );
    equal( "leaves it as it is", pel( field2 ), BLUE );
    set( field, 0, CCI_BACKGROUND, CCV_DEFAULT );
    equal( "CCV_DEFAULT: the next one counts", pel( field ), BLUE );
    set( HWND_DESKTOP, CCF_APPLICATION, CCI_BACKGROUND, CCV_DEFAULT );
    equal( "and the next", pel( field ), GREEN );
    set( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND, CCV_DEFAULT );
    equal( "and the control's own default", pel( field ), white );
    equal( "a colour that is none", set( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND, 0x01000000L ), FALSE );
}

/* Another program of the session changes the global colour. */
static void from_another( HAB hab )
{
    char        self[CCHMAXPATH], args[CCHMAXPATH + 16], fail[64];
    PTIB        ptib;
    PPIB        ppib;
    RESULTCODES rc;
    QMSG        qmsg;
    int         i;

    DosGetInfoBlocks( &ptib, &ppib );
    DosQueryModuleName( ppib->pib_hmte, sizeof( self ), (PCH)self );
    memset( args, 0, sizeof( args ) );
    sprintf( args, "%s", self );
    strcpy( args + strlen( args ) + 1, CHILD );
    heard = 0;
    equal( "another program of the session", DosExecPgm( (PCHAR)fail, sizeof( fail ), EXEC_SYNC, (PCSZ)args, NULL, &rc, (PCSZ)self ), 0 );
    equal( "sets the global colour", (LONG)rc.codeResult, 0 );
    for( i = 0; i < 100 && heard == 0; i++ ) {
        while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
        DosSleep( 50 );
    }
    equal( "this one hears of it", heard, 1 );
    equal( "and is drawn in it", pel( field ), GREEN );
    set( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND, CCV_DEFAULT );
}

int main( int argc, char **argv )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    HWND  frame;
    ULONG fcf = FCF_TITLEBAR | FCF_SIZEBORDER;

#ifdef __WATCOMC__
    HMODULE hmod;
    if( DosLoadModule( NULL, 0, (PCSZ)"PMMERGE", &hmod ) != 0
     || DosQueryProcAddr( hmod, 5470, NULL, (PFN *)&WinQueryControlColors ) != 0
     || DosQueryProcAddr( hmod, 5471, NULL, (PFN *)&WinSetControlColors ) != 0 ) {
        printf( "pm_ctlcolor_test: no PMMERGE: FAIL\n" );
        return 1;
    }
#endif
    if( argc > 1 && strcmp( argv[1], CHILD ) == 0 ) {
        int ok = set( HWND_DESKTOP, CCF_GLOBAL, CCI_BACKGROUND, GREEN );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return ok ? 0 : 2;
    }
    WinRegisterClass( hab, (PCSZ)"ColorTest", WndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"ColorTest", (PCSZ)"Colours", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 50, 50, 400, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW );
    field = WinCreateWindow( client, WC_ENTRYFIELD, (PCSZ)"", WS_VISIBLE | ES_MARGIN, 20, 20, 120, 30, client, HWND_TOP, 1, NULL, NULL );
    field2 = WinCreateWindow( client, WC_ENTRYFIELD, (PCSZ)"", WS_VISIBLE | ES_MARGIN, 20, 80, 120, 30, client, HWND_TOP, 2, NULL, NULL );
    WinUpdateWindow( frame );

    asked();
    changed();
    from_another( hab );

    printf( "pm_ctlcolor_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
