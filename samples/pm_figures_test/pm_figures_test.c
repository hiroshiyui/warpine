/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_figures_test.c - areas, paths and mixes for Warpine, at any scale
 *
 * The window draws, on every WM_PAINT, a pie filled through an area
 * (GpiBeginArea / GpiPartialArc / GpiEndArea), an arch filled and outlined
 * through paths (GpiBeginPath, GpiPartialArc, GpiCloseFigure, GpiFillPath,
 * GpiOutlinePath), a dashed circle (LINETYPE_LONGDASH), and XOR rubber bands
 * (FM_XOR): one drawn once across a filled box and white, one drawn twice,
 * which leaves no trace; then text, half of it inverted by a GpiBitBlt
 * with ROP_DSTINVERT, and the whole copied beside it by a GpiBitBlt from
 * the window to itself (ROP_SRCCOPY); and text at a character angle
 * (GpiSetCharAngle) and with a shear (GpiSetCharShear) below the results,
 * and a wide arc stroked from a path (GpiStrokePath, GpiSetLineWidthGeom).
 * On the first WM_PAINT it reads pels back with
 * GpiQueryPel; each check is shown in the window and written to stdout:
 *
 *   pm_figures_test: <name>: ok
 *   pm_figures_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_figures_test: done <passed>/<total>". The checks hold at
 * any display scale (WARPINE_SCALE); the picture is what the goldens of
 * the integration tests compare, at 1x and, in host pixels, at 2x.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOSFILEMGR
#include <os2.h>
#include <string.h>

#define N_CHECKS_MAX 16
#define LINE_H       16
#define PICTURE_X    340   /* left edge of the picture */

static HAB   hab;
static BOOL  checked = FALSE;
static int   n_checks = 0;
static int   n_passed = 0;
static char  results[N_CHECKS_MAX][64];

/* ---------- helpers (no libc printf) ---------- */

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

static void check( const char *name, LONG got, LONG want )
{
    char line[128];
    char *p;

    if( n_checks >= N_CHECKS_MAX ) return;
    p = append_str( results[n_checks], name );
    if( got == want ) {
        append_str( p, ": ok" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        append_long( p, want );
    }
    strcpy( line, "pm_figures_test: " );
    strcat( line, results[n_checks] );
    strcat( line, "\r\n" );
    write_stdout( line );
    n_checks++;
}

static LONG pel_at( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x;
    pt.y = y;
    return GpiQueryPel( hps, &pt );
}

static void move_to( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x;
    pt.y = y;
    GpiMove( hps, &pt );
}

static void line_to( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x;
    pt.y = y;
    GpiLine( hps, &pt );
}

static void box( HPS hps, LONG control, LONG x1, LONG y1, LONG x2, LONG y2 )
{
    POINTL pt;
    move_to( hps, x1, y1 );
    pt.x = x2;
    pt.y = y2;
    GpiBox( hps, control, &pt, 0, 0 );
}

static void partial_arc( HPS hps, LONG cx, LONG cy, LONG r, LONG start, LONG sweep )
{
    POINTL pt;
    pt.x = cx;
    pt.y = cy;
    GpiPartialArc( hps, &pt, MAKEFIXED( r, 0 ), MAKEFIXED( start, 0 ), MAKEFIXED( sweep, 0 ) );
}

/* ---------- the picture ---------- */

/* An arch: two upright sides joined by a half circle of radius 40 over
 * (x0 + 160, top - 65). Left in the current path. */
static void arch_path( HPS hps, LONG x0, LONG top )
{
    GpiBeginPath( hps, 1 );
    move_to( hps, x0 + 200, top - 105 );
    line_to( hps, x0 + 200, top - 65 );
    partial_arc( hps, x0 + 160, top - 65, 40, 0, 180 );
    line_to( hps, x0 + 120, top - 105 );
    GpiCloseFigure( hps );
    GpiEndPath( hps );
}

static void draw_picture( HPS hps, LONG top )
{
    LONG x0 = PICTURE_X;

    /* A pie: an area bounded by a partial arc from 30 to 300 degrees. */
    GpiSetColor( hps, CLR_RED );
    GpiBeginArea( hps, BA_BOUNDARY | BA_ALTERNATE );
    move_to( hps, x0 + 50, top - 65 );
    partial_arc( hps, x0 + 50, top - 65, 40, 30, 270 );
    line_to( hps, x0 + 50, top - 65 );
    GpiEndArea( hps );

    /* The arch, filled, then outlined. */
    GpiSetColor( hps, CLR_DARKGREEN );
    arch_path( hps, x0, top );
    GpiFillPath( hps, 1, FPATH_ALTERNATE );
    GpiSetColor( hps, CLR_BLACK );
    arch_path( hps, x0, top );
    GpiOutlinePath( hps, 1, 0 );

    /* A dashed circle. */
    GpiSetColor( hps, CLR_DARKBLUE );
    GpiSetLineType( hps, LINETYPE_LONGDASH );
    move_to( hps, x0 + 255, top - 65 );
    GpiFullArc( hps, DRO_OUTLINE, MAKEFIXED( 35, 0 ) );
    GpiSetLineType( hps, LINETYPE_DEFAULT );

    /* A filled box, a rubber band drawn once across it and the white, and
     * one drawn twice inside that band, which leaves nothing. */
    GpiSetColor( hps, CLR_BLUE );
    box( hps, DRO_FILL, x0 + 10, top - 200, x0 + 130, top - 130 );
    GpiSetMix( hps, FM_XOR );
    GpiSetColor( hps, CLR_YELLOW );
    box( hps, DRO_OUTLINE, x0 + 40, top - 190, x0 + 260, top - 140 );
    move_to( hps, x0 + 20, top - 210 );
    line_to( hps, x0 + 280, top - 120 );
    box( hps, DRO_OUTLINE, x0 + 150, top - 180, x0 + 250, top - 150 );
    box( hps, DRO_OUTLINE, x0 + 150, top - 180, x0 + 250, top - 150 );
    GpiSetMix( hps, FM_OVERPAINT );

    /* Text, its left half inverted, and the whole copied to its right. */
    {
        POINTL apt[3];
        GpiSetColor( hps, CLR_BLACK );
        apt[0].x = x0 + 14; apt[0].y = top - 255;
        GpiCharStringAt( hps, &apt[0], 9, "Warp Text" );
        apt[0].x = x0 + 10; apt[0].y = top - 262;
        apt[1].x = x0 + 50; apt[1].y = top - 236;
        GpiBitBlt( hps, NULLHANDLE, 2, apt, ROP_DSTINVERT, BBO_IGNORE );
        apt[0].x = x0 + 150; apt[0].y = top - 262;
        apt[1].x = x0 + 230; apt[1].y = top - 236;
        apt[2].x = x0 + 10;  apt[2].y = top - 262;
        GpiBitBlt( hps, hps, 3, apt, ROP_SRCCOPY, BBO_IGNORE );
    }

    /* Rotated and sheared text under the results. */
    {
        GRADIENTL angle;
        POINTL    pt, shear;
        angle.x = 1; angle.y = 1;
        GpiSetCharAngle( hps, &angle );
        pt.x = 30; pt.y = top - 330;
        GpiCharStringAt( hps, &pt, 7, "Rotated" );
        angle.x = 1; angle.y = 0;
        GpiSetCharAngle( hps, &angle );
        shear.x = 1; shear.y = 2;
        GpiSetCharShear( hps, &shear );
        pt.x = 150; pt.y = top - 300;
        GpiCharStringAt( hps, &pt, 7, "Sheared" );
        shear.x = 0; shear.y = 1;
        GpiSetCharShear( hps, &shear );
    }

    /* A half circle stroked 6 pels wide with round ends. */
    GpiBeginPath( hps, 1 );
    move_to( hps, 310, top - 340 );
    partial_arc( hps, 280, top - 340, 30, 0, 180 );
    GpiEndPath( hps );
    GpiSetColor( hps, CLR_DARKRED );
    GpiSetLineWidthGeom( hps, 6 );
    GpiSetLineEnd( hps, LINEEND_ROUND );
    GpiStrokePath( hps, 1, 0 );
    GpiSetLineWidthGeom( hps, 1 );
    GpiSetLineEnd( hps, LINEEND_DEFAULT );
}

/* ---------- the checks, on the picture's pels ---------- */

static void run_checks( HPS hps, LONG top )
{
    LONG x0 = PICTURE_X;
    LONG bg = pel_at( hps, x0 + 100, top - 115 );

    check( "area pie fills its sweep", pel_at( hps, x0 + 30, top - 65 ), CLR_RED );
    check( "area pie leaves the rest", pel_at( hps, x0 + 75, top - 60 ) == bg, TRUE );
    check( "path fill inside the arch", pel_at( hps, x0 + 160, top - 75 ), CLR_DARKGREEN );
    check( "path outline on the arc's top", pel_at( hps, x0 + 160, top - 25 ), CLR_BLACK );
    check( "path outline on a side", pel_at( hps, x0 + 120, top - 90 ), CLR_BLACK );
    check( "XOR once changes white", pel_at( hps, x0 + 200, top - 140 ) == bg, FALSE );
    check( "XOR once changes the box", pel_at( hps, x0 + 40, top - 170 ) == CLR_BLUE, FALSE );
    check( "XOR twice restores", pel_at( hps, x0 + 240, top - 150 ) == bg, TRUE );
    check( "DSTINVERT inverts white", pel_at( hps, x0 + 12, top - 260 ) == bg, FALSE );
    check( "DSTINVERT leaves the rest", pel_at( hps, x0 + 70, top - 260 ) == bg, TRUE );
    check( "stroked arc's top", pel_at( hps, 280, top - 310 ), CLR_DARKRED );
    check( "stroked arc's hollow", pel_at( hps, 280, top - 330 ) == bg, TRUE );
    check( "SRCCOPY copies the window", pel_at( hps, x0 + 152, top - 260 ), pel_at( hps, x0 + 12, top - 260 ) );
}

static void draw_results( HPS hps, LONG top )
{
    POINTL pt;
    char   line[80];
    int    i;

    GpiSetColor( hps, CLR_BLACK );
    pt.x = 8;
    pt.y = top - LINE_H;
    for( i = 0; i < n_checks; i++ ) {
        GpiCharStringAt( hps, &pt, strlen( results[i] ), results[i] );
        pt.y -= LINE_H;
    }
    strcpy( line, "passed " );
    append_long( line + strlen( line ), n_passed );
    strcat( line, "/" );
    append_long( line + strlen( line ), n_checks );
    GpiCharStringAt( hps, &pt, strlen( line ), line );
}

MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT:
    {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, CLR_WHITE );
        draw_picture( hps, rcl.yTop );
        if( !checked ) {
            char line[64];
            checked = TRUE;
            run_checks( hps, rcl.yTop );
            strcpy( line, "pm_figures_test: done " );
            append_long( line + strlen( line ), n_passed );
            strcat( line, "/" );
            append_long( line + strlen( line ), n_checks );
            strcat( line, "\r\n" );
            write_stdout( line );
        }
        draw_results( hps, rcl.yTop );
        WinEndPaint( hps );
        return 0;
    }
    case WM_CLOSE:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    HWND  hwndFrame, hwndClient;
    QMSG  qmsg;
    ULONG flFrameFlags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SIZEBORDER | FCF_MINMAX |
                         FCF_SYSMENU | FCF_TASKLIST;

    hab = WinInitialize( 0 );
    if( hab == 0 ) return 1;
    hmq = WinCreateMsgQueue( hab, 0 );
    if( hmq == 0 ) {
        WinTerminate( hab );
        return 1;
    }

    WinRegisterClass( hab, "PMFiguresTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    hwndFrame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flFrameFlags,
                                    "PMFiguresTest", "Warpine areas, paths and mixes",
                                    0, NULLHANDLE, 0, &hwndClient );
    if( hwndFrame == 0 ) {
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return 1;
    }

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( hwndFrame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
