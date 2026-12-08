/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_ctlpp_test - presentation parameters of a slider and a value set,
 * after the PM Guide's tables: the slider's ribbon strip in
 * PP_HILITEBACKGROUNDCOLOR, its button arrows in PP_ARROWCOLOR; the value
 * set's item borders in PP_BORDERCOLOR and its selection box in
 * PP_HILITEBACKGROUNDCOLOR; the slider's shaft and arm edges in
 * PP_BORDERLIGHTCOLOR / PP_BORDERDARKCOLOR; a circular slider's tick
 * marks, knob and button glyphs in PP_ARROWCOLOR and its buttons in
 * PP_BUTTONBACKGROUNDCOLOR. Prints one ok / FAIL line per check, then
 * "pm_ctlpp_test: done <passed>/<total>"; the integration test dumps the
 * screen and counts the colours. */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define RIBBON_GREEN 0x0000C000L
#define ARROW_RED    0x00FF0000L
#define BORDER_BLUE  0x000000FFL
#define SELECT_MAG   0x00FF00FFL
#define ID_SLIDER    10
#define ID_VALUESET  11
#define ID_TIMER     1

#define EDGE_YELLOW  0x00FFFF00L
#define EDGE_NAVY    0x00000080L
#define CIRC_ORANGE  0x00FF8000L
#define BUTTON_CYAN  0x0000FFFFL
#define ID_CIRC      12

#ifndef PP_ARROWCOLOR
#define PP_ARROWCOLOR 61L
#endif

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_ctlpp_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

static BOOL set_rgb( HWND hwnd, ULONG id, ULONG rgb )
{
    return( WinSetPresParam( hwnd, id, sizeof( rgb ), &rgb ) );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    HAB      hab = WinInitialize( 0 );
    HMQ      hmq = WinCreateMsgQueue( hab, 0 );
    ULONG    fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    HWND     frame, client, slider, vs, circ;
    SLDCDATA sd;
    VSCDATA  vd;
    ULONG    id, rgb;
    QMSG     qmsg;
    int      r, c;

    WinRegisterClass( hab, "CtlPP", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "CtlPP", "Control colours", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 420, 260, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );

    memset( &sd, 0, sizeof( sd ) );
    sd.cbSize = sizeof( sd );
    sd.usScale1Increments = 10;
    sd.usScale1Spacing = 30;
    slider = WinCreateWindow( client, WC_SLIDER, "", WS_VISIBLE | SLS_HORIZONTAL | SLS_RIBBONSTRIP | SLS_BUTTONSLEFT,
                              10, 150, 380, 50, client, HWND_TOP, ID_SLIDER, &sd, NULL );
    WinSendMsg( slider, SLM_SETSLIDERINFO, MPFROM2SHORT( SMA_SLIDERARMPOSITION, SMA_INCREMENTVALUE ), MPFROMSHORT( 8 ) );
    check( "PP_HILITEBACKGROUNDCOLOR on the slider", set_rgb( slider, PP_HILITEBACKGROUNDCOLOR, RIBBON_GREEN ) );
    check( "PP_ARROWCOLOR on the slider", set_rgb( slider, PP_ARROWCOLOR, ARROW_RED ) );
    check( "PP_BORDERLIGHTCOLOR on the slider", set_rgb( slider, PP_BORDERLIGHTCOLOR, EDGE_YELLOW ) );
    check( "PP_BORDERDARKCOLOR on the slider", set_rgb( slider, PP_BORDERDARKCOLOR, EDGE_NAVY ) );
    rgb = 0;
    check( "  read back", WinQueryPresParam( slider, PP_ARROWCOLOR, 0, &id, sizeof( rgb ), &rgb, QPF_NOINHERIT )
                          == sizeof( rgb ) && rgb == ARROW_RED );

    memset( &vd, 0, sizeof( vd ) );
    vd.cbSize = sizeof( vd );
    vd.usRowCount = 2;
    vd.usColumnCount = 3;
    vs = WinCreateWindow( client, WC_VALUESET, "", WS_VISIBLE | VS_RGB | VS_ITEMBORDER | VS_BORDER,
                          10, 10, 240, 120, client, HWND_TOP, ID_VALUESET, &vd, NULL );
    for( r = 1; r <= 2; r++ )
        for( c = 1; c <= 3; c++ )
            WinSendMsg( vs, VM_SETITEM, MPFROM2SHORT( r, c ), MPFROMLONG( 0x00FFFFFFL ) );
    WinSendMsg( vs, VM_SELECTITEM, MPFROM2SHORT( 1, 2 ), 0 );
    check( "PP_BORDERCOLOR on the value set", set_rgb( vs, PP_BORDERCOLOR, BORDER_BLUE ) );
    check( "PP_HILITEBACKGROUNDCOLOR on the value set", set_rgb( vs, PP_HILITEBACKGROUNDCOLOR, SELECT_MAG ) );

    circ = WinCreateWindow( client, WC_CIRCULARSLIDER, "", WS_VISIBLE, 280, 10, 120, 120, client, HWND_TOP,
                            ID_CIRC, NULL, NULL );
    check( "PP_ARROWCOLOR on the circular slider", set_rgb( circ, PP_ARROWCOLOR, CIRC_ORANGE ) );
    check( "PP_BUTTONBACKGROUNDCOLOR on the circular slider", set_rgb( circ, PP_BUTTONBACKGROUNDCOLOR, BUTTON_CYAN ) );

    printf( "pm_ctlpp_test: done %d/%d\n", passed, total );
    fflush( stdout );
    WinStartTimer( hab, client, ID_TIMER, 3000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
