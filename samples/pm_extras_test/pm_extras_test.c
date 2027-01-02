/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_extras_test.c - the calls no public document describes and Warpine
 * designed itself (ADR-0218), as a 32-bit and as a WE program (we.mk).
 *
 *   - GpiCreateEllipticRegion, GpiCreateRoundRectRegion and
 *     GpiCreatePolygonRegion: the regions hold what the shapes with the
 *     same arguments paint (GpiQueryPel against GpiPtInRegion).
 *   - WinDrawBorder's DB_RAISED and DB_DEPRESSED: a border lit from the top
 *     left, and one lit from the bottom right.
 *   - DosSysCtl: the process is not being debugged.
 *   - The font dialog's FNTM_COLORCHANGED: its procedure applies colours to
 *     the sample as the Shell's Color Palette does (WM_WRPAPPLYPALETTE),
 *     hears of each, and OK writes them back.
 *   - The file dialog's read-only check box (WRP_FDS_READONLYBOX,
 *     DID_READ_ONLY): starts as fl says, and OK tells its state in fl.
 *     With the argument "dialog" only that dialog is shown, and stays.
 *
 * With the argument "picture" only the picture is shown, without the checks,
 * which take long on a busy machine.
 *
 * With the argument "font" only the font dialog is shown, for a colour
 * dragged from the Color Palette: each one told is a line of output, and
 * after OK the two written back.
 *
 * Each check is written to stdout:
 *
 *   pm_extras_test: <name>: ok
 *   pm_extras_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_extras_test: done <passed>/<total>". The window then
 * shows the shapes as a picture.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_WINSTDFILE
#define INCL_WINSTDFONT
#define INCL_WINSTDDRAG
#define INCL_DOSFILEMGR
#define INCL_DOSERRORS
#define INCL_ERRORS
#define INCL_WINERRORS
#define INCL_GPIERRORS
#include <os2.h>
#include <string.h>

#ifndef POLYGON_WINDING
#define POLYGON_WINDING 2
#endif
#ifdef __WATCOMC__
/* Not in Open Watcom's headers, though in its import library. */
HRGN APIENTRY GpiCreatePolygonRegion( HPS hps, ULONG ulCount, PPOLYGON paplgn, ULONG flOptions );
#endif

#ifndef DB_RAISED
#define DB_RAISED    0x0400
#define DB_DEPRESSED 0x0800
#endif

#ifndef DOSSYSCTL_AM_I_DEBUGGED
#define DOSSYSCTL_AM_I_DEBUGGED 2
APIRET APIENTRY DosSysCtl( ULONG ulFunction, PVOID pvData );
#endif

#ifdef __WATCOMC__
/* Warpine's own (os2/warpine.h). */
#define WM_WRPAPPLYPALETTE     0x0FB8
#define WRP_PALETTE_FOREGROUND 1
#define WRP_FDS_READONLYBOX    0x20000000
#define WRP_FDS_READONLY       0x10000000
#else
#include <os2/warpine.h>
#endif

#ifndef DID_READ_ONLY
#define DID_READ_ONLY 269
#endif

#define WM_DIALOGS ( WM_USER + 1 )    /* to the client: open the dialogs */

#define GRID_W 90      /* the pels compared, from the window's origin */
#define GRID_H 60

static HAB  hab;
static int  n_checks = 0;
static int  n_passed = 0;
static BOOL checked = FALSE;

/* ---------- output (no libc printf) ---------- */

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
    ULONG u = n < 0 ? 0 - (ULONG)n : (ULONG)n;
    if( n < 0 ) *p++ = '-';
    do { tmp[i++] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    while( i ) *p++ = tmp[--i];
    *p = '\0';
    return p;
}

static void put_line( char *line, char *end )
{
    ULONG written;
    end = append_str( end, "\r\n" );
    DosWrite( 1, line, (ULONG)( end - line ), &written );
}

static void check( const char *name, LONG got, LONG want )
{
    char line[200];
    char *p = append_str( append_str( line, "pm_extras_test: " ), name );

    n_checks++;
    if( got == want ) {
        n_passed++;
        p = append_str( p, ": ok" );
    } else {
        p = append_long( append_str( p, ": FAIL got " ), got );
        p = append_long( append_str( p, " want " ), want );
    }
    put_line( line, p );
}

static LONG last_error( void )
{
    return ERRORIDERROR( WinGetLastError( hab ) );
}

/* ---------- regions of a shape ---------- */

static void move_to( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x;
    pt.y = y;
    GpiMove( hps, &pt );
}

/* The pels of the grid where being in `rgn` and being red differ. */
static LONG differing( HPS hps, HRGN rgn )
{
    POINTL pt;
    LONG   n = 0;

    for( pt.y = 0; pt.y < GRID_H; pt.y++ )
        for( pt.x = 0; pt.x < GRID_W; pt.x++ )
            if( ( GpiPtInRegion( hps, rgn, &pt ) == PRGN_INSIDE ) != ( GpiQueryPel( hps, &pt ) == CLR_RED ) ) n++;
    return n;
}

/* An L of six points and a square in it; the first point of the L is the
 * current position, as GpiPolygons takes it. */
static void polygons( HPS hps, PPOINTL ell, PPOINTL square, PPOLYGON pg, LONG x, LONG y )
{
    static const LONG lx[5] = { 70, 70, 40, 40, 0 }, ly[5] = { 0, 25, 25, 50, 50 };
    static const LONG sx[4] = { 10, 30, 30, 10 }, sy[4] = { 8, 8, 20, 20 };
    int i;

    for( i = 0; i < 5; i++ ) { ell[i].x = x + lx[i]; ell[i].y = y + ly[i]; }
    for( i = 0; i < 4; i++ ) { square[i].x = x + sx[i]; square[i].y = y + sy[i]; }
    pg[0].ulPoints = 5; pg[0].aPointl = ell;
    pg[1].ulPoints = 4; pg[1].aPointl = square;
    move_to( hps, x, y );
}

static void region_checks( HPS hps )
{
    RECTL   rc;
    POINTL  pt, ell[5], square[4];
    POLYGON pg[2];
    HRGN    rgn;

    WinSetRect( hab, &rc, 10, 5, 80, 45 );
    rgn = GpiCreateEllipticRegion( hps, &rc );
    check( "GpiCreateEllipticRegion", rgn != NULLHANDLE, TRUE );
    check( "an ellipse is a complex region", GpiQueryRegionBox( hps, rgn, &rc ), RGN_COMPLEX );
    check( "its box is the rectangle: left", rc.xLeft, 10 );
    check( "its box is the rectangle: top", rc.yTop, 45 );
    pt.x = 45; pt.y = 25;
    check( "the centre is in it", GpiPtInRegion( hps, rgn, &pt ), PRGN_INSIDE );
    pt.x = 12; pt.y = 7;
    check( "a corner is not", GpiPtInRegion( hps, rgn, &pt ), PRGN_OUTSIDE );
    GpiDestroyRegion( hps, rgn );
    WinSetRect( hab, &rc, 30, 5, 10, 45 );
    check( "a rectangle the wrong way round", (LONG)GpiCreateEllipticRegion( hps, &rc ), RGN_ERROR );
    check( "-> PMERR_INV_RECT", last_error(), PMERR_INV_RECT );

    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    move_to( hps, 8, 6 );
    pt.x = 78; pt.y = 50;
    rgn = GpiCreateRoundRectRegion( hps, &pt, 30, 20 );
    check( "GpiCreateRoundRectRegion", rgn != NULLHANDLE, TRUE );
    GpiBox( hps, DRO_OUTLINEFILL, &pt, 30, 20 );
    check( "it holds what GpiBox paints", differing( hps, rgn ), 0 );
    GpiDestroyRegion( hps, rgn );
    check( "a negative rounding", (LONG)GpiCreateRoundRectRegion( hps, &pt, -1, 20 ), RGN_ERROR );
    check( "-> PMERR_INV_BOX_ROUNDING_PARM", last_error(), PMERR_INV_BOX_ROUNDING_PARM );

    GpiErase( hps );
    polygons( hps, ell, square, pg, 5, 5 );
    rgn = GpiCreatePolygonRegion( hps, 2, pg, POLYGON_BOUNDARY );
    check( "GpiCreatePolygonRegion", rgn != NULLHANDLE, TRUE );
    GpiPolygons( hps, 2, pg, POLYGON_BOUNDARY, POLYGON_INCL );
    check( "it holds what GpiPolygons paints", differing( hps, rgn ), 0 );
    pt.x = 25; pt.y = 18;
    check( "the inner polygon is a hole", GpiPtInRegion( hps, rgn, &pt ), PRGN_OUTSIDE );
    GpiDestroyRegion( hps, rgn );
    move_to( hps, 5, 5 );
    rgn = GpiCreatePolygonRegion( hps, 2, pg, POLYGON_BOUNDARY | POLYGON_WINDING );
    check( "with POLYGON_WINDING it is not", GpiPtInRegion( hps, rgn, &pt ), PRGN_INSIDE );
    GpiDestroyRegion( hps, rgn );
    check( "an unknown option", (LONG)GpiCreatePolygonRegion( hps, 2, pg, 8 ), RGN_ERROR );
    check( "-> PMERR_INV_AREA_CONTROL", last_error(), PMERR_INV_AREA_CONTROL );
}

/* ---------- raised and sunken borders ---------- */

static LONG pel_at( HPS hps, LONG x, LONG y )
{
    POINTL pt;
    pt.x = x;
    pt.y = y;
    return GpiQueryPel( hps, &pt );
}

static void border_checks( HPS hps )
{
    RECTL r;
    LONG  lit, shaded;

    WinSetRect( hab, &r, 10, 10, 50, 40 );
    check( "DB_RAISED", WinDrawBorder( hps, &r, 2, 2, 0, CLR_YELLOW, DB_RAISED | DB_INTERIOR ), TRUE );
    lit = pel_at( hps, 10, 25 );
    shaded = pel_at( hps, 49, 25 );
    check( "the left side is lit, the right one shaded", lit != shaded, TRUE );
    check( "the top as the left", pel_at( hps, 30, 39 ), lit );
    check( "the bottom as the right", pel_at( hps, 30, 10 ), shaded );
    check( "the interior in clrBack", pel_at( hps, 30, 25 ), CLR_YELLOW );
    check( "DB_DEPRESSED", WinDrawBorder( hps, &r, 2, 2, 0, CLR_YELLOW, DB_DEPRESSED ), TRUE );
    check( "the left side is shaded", pel_at( hps, 11, 25 ), shaded );
    check( "the right one lit", pel_at( hps, 48, 25 ), lit );
    check( "both at once", WinDrawBorder( hps, &r, 2, 2, 0, 0, DB_RAISED | DB_DEPRESSED ), FALSE );
    check( "-> PMERR_INV_DRAW_BORDER_OPTION", last_error(), PMERR_INV_DRAW_BORDER_OPTION );
}

/* ---------- the picture ---------- */

/* `rgn` in `color`, framed in black, then destroyed. */
static void show_region( HPS hps, HRGN rgn, LONG color )
{
    SIZEL frame;

    GpiSetColor( hps, color );
    GpiPaintRegion( hps, rgn );
    GpiSetColor( hps, CLR_BLACK );
    frame.cx = 2; frame.cy = 2;
    GpiFrameRegion( hps, rgn, &frame );
    GpiDestroyRegion( hps, rgn );
}

static void draw_picture( HPS hps, PRECTL prcl )
{
    RECTL   rc;
    POINTL  pt, ell[5], square[4];
    POLYGON pg[2];
    LONG    y = prcl->yTop - 110;

    WinFillRect( hps, prcl, CLR_WHITE );
    WinSetRect( hab, &rc, 20, y, 160, y + 90 );
    show_region( hps, GpiCreateEllipticRegion( hps, &rc ), CLR_CYAN );
    move_to( hps, 180, y );
    pt.x = 320; pt.y = y + 90;
    show_region( hps, GpiCreateRoundRectRegion( hps, &pt, 50, 40 ), CLR_YELLOW );
    polygons( hps, ell, square, pg, 350, y + 10 );
    show_region( hps, GpiCreatePolygonRegion( hps, 2, pg, POLYGON_BOUNDARY ), CLR_PINK );

    WinSetRect( hab, &rc, 0, 0, prcl->xRight, y - 20 );
    WinFillRect( hps, &rc, SYSCLR_BUTTONMIDDLE );
    WinSetRect( hab, &rc, 20, y - 90, 160, y - 40 );
    WinDrawBorder( hps, &rc, 2, 2, 0, 0, DB_RAISED );
    WinSetRect( hab, &rc, 180, y - 90, 320, y - 40 );
    WinDrawBorder( hps, &rc, 2, 2, 0, 0, DB_DEPRESSED );
    WinSetRect( hab, &rc, 350, y - 90, 420, y - 40 );
    WinDrawBorder( hps, &rc, 12, 8, 0, CLR_WHITE, DB_RAISED | DB_INTERIOR );
}

/* ---------- the font dialog's colours ---------- */

static LONG font_told[4];     /* FNTM_COLORCHANGED's parameters, twice */
static int  n_font_told = 0;
static LONG previews = 0;
static BOOL font_only = FALSE;      /* the argument "font" */

/* What the Color Palette's Apply to... posts. */
static void apply_color( HWND hwnd, PSZ item, ULONG flags )
{
    WinPostMsg( hwnd, WM_WRPAPPLYPALETTE, MPFROMLONG( DrgAddStrHandle( item ) ), MPFROMLONG( flags ) );
}

/* "pm_extras_test: <what> <a> <b>" */
static void put_colors( PSZ what, LONG a, LONG b )
{
    char line[80];

    put_line( line, append_long( append_str( append_long( append_str( append_str( append_str( line, "pm_extras_test: " ),
                                                                                  what ), " " ), a ), " " ), b ) );
}

MRESULT EXPENTRY FontProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HWND sample;

    if( font_only ) {
        if( msg == FNTM_COLORCHANGED ) put_colors( "told", LONGFROMMP( mp1 ), LONGFROMMP( mp2 ) );
        return WinDefFontDlgProc( hwnd, msg, mp1, mp2 );
    }

    switch( msg ) {
    case WM_INITDLG:
        sample = WinWindowFromID( hwnd, DID_SAMPLE );
        apply_color( sample, "DRF_WRPCOLOR|#FF0000", WRP_PALETTE_FOREGROUND );
        apply_color( sample, "DRF_WRPCOLOR|#102030", 0 );
        break;
    case FNTM_COLORCHANGED:
        if( n_font_told < 4 ) {
            font_told[n_font_told++] = LONGFROMMP( mp1 );
            font_told[n_font_told++] = LONGFROMMP( mp2 );
        }
        /* Both heard of: OK. */
        if( n_font_told == 4 ) WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( DID_OK ), 0 );
        return 0;
    case FNTM_UPDATEPREVIEW:
        previews++;
        break;
    }
    return WinDefFontDlgProc( hwnd, msg, mp1, mp2 );
}

static void font_checks( HWND owner )
{
    FONTDLG fd;
    char    family[FACESIZE];

    memset( &fd, 0, sizeof( fd ) );
    strcpy( family, "IBM Plex Sans" );
    fd.cbSize = sizeof( fd );
    fd.fl = FNTS_CENTER;
    fd.pfnDlgProc = (PFNWP)FontProc;
    fd.pszFamilyname = family;
    fd.usFamilyBufLen = sizeof( family );
    fd.fxPointSize = MAKEFIXED( 12, 0 );
    fd.clrFore = CLR_BLACK;
    fd.clrBack = CLR_WHITE;
    if( font_only ) {
        WinFontDlg( HWND_DESKTOP, owner, &fd );
        put_colors( "written", fd.clrFore, fd.clrBack );
        WinPostMsg( owner, WM_QUIT, 0, 0 );
        return;
    }
    check( "WinFontDlg", WinFontDlg( HWND_DESKTOP, owner, &fd ) != NULLHANDLE, TRUE );
    check( "-> DID_OK", fd.lReturn, DID_OK );
    check( "FNTM_COLORCHANGED, twice", n_font_told, 4 );
    check( "mp1: the text's colour", font_told[0], CLR_RED );
    check( "mp2: CLRC_FOREGROUND", font_told[1], CLRC_FOREGROUND );
    check( "mp1: the background's colour", font_told[2], 0x102030 );
    check( "mp2: CLRC_BACKGROUND", font_told[3], CLRC_BACKGROUND );
    check( "FNTM_UPDATEPREVIEW with it", previews >= 1, TRUE );
    check( "OK writes clrFore", fd.clrFore, CLR_RED );
    check( "and clrBack", fd.clrBack, 0x102030 );
}

/* ---------- the file dialog's read-only box ---------- */

static BOOL show_only = FALSE;      /* the argument "dialog" */
static BOOL picture_only = FALSE;   /* the argument "picture" */
static LONG box_at_start = -1;

MRESULT EXPENTRY FileProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG && !show_only ) {
        box_at_start = (LONG)WinQueryButtonCheckstate( hwnd, DID_READ_ONLY );
        WinSendDlgItemMsg( hwnd, DID_READ_ONLY, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( DID_OK ), 0 );
    }
    return WinDefFileDlgProc( hwnd, msg, mp1, mp2 );
}

/* An Open dialog with the box; its FILEDLG's fl afterwards. */
static ULONG open_dialog( HWND owner, ULONG state, LONG *result )
{
    FILEDLG fd;

    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.fl = FDS_CENTER | FDS_OPEN_DIALOG | WRP_FDS_READONLYBOX | state;
    fd.pfnDlgProc = (PFNWP)FileProc;
    strcpy( fd.szFullFile, "C:\\EXTRAS.TXT" );
    if( WinFileDlg( HWND_DESKTOP, owner, &fd ) == NULLHANDLE ) return 0;
    *result = fd.lReturn;
    return fd.fl;
}

static void file_checks( HWND owner )
{
    LONG  result = -1;
    ULONG fl;

    fl = open_dialog( owner, 0, &result );
    check( "WinFileDlg -> DID_OK", result, DID_OK );
    check( "DID_READ_ONLY starts clear", box_at_start, 0 );
    check( "clicked: WRP_FDS_READONLY in fl", fl, FDS_CENTER | FDS_OPEN_DIALOG | WRP_FDS_READONLYBOX | WRP_FDS_READONLY );
    fl = open_dialog( owner, WRP_FDS_READONLY, &result );
    check( "DID_READ_ONLY starts checked", box_at_start, 1 );
    check( "clicked: cleared in fl", fl, FDS_CENTER | FDS_OPEN_DIALOG | WRP_FDS_READONLYBOX );
}

/* ---------- the window ---------- */

MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS   hps;
    RECTL rc;
    char  line[64];

    switch( msg ) {
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        if( show_only && !checked ) {
            checked = TRUE;
            WinPostMsg( hwnd, WM_DIALOGS, 0, 0 );
        }
        if( !checked && !picture_only ) {
            checked = TRUE;
            /* A TRUE here would be ERROR_INVALID_FUNCTION's value, 1. */
            check( "DosSysCtl: not being debugged", (LONG)DosSysCtl( DOSSYSCTL_AM_I_DEBUGGED, NULL ), FALSE );
            check( "DosSysCtl: another function", (LONG)DosSysCtl( 3, NULL ), ERROR_INVALID_FUNCTION );
            region_checks( hps );
            border_checks( hps );
            WinPostMsg( hwnd, WM_DIALOGS, 0, 0 );
        }
        WinQueryWindowRect( hwnd, &rc );
        draw_picture( hps, &rc );
        WinEndPaint( hps );
        return 0;
    case WM_DIALOGS:
        if( show_only ) {
            LONG result;
            open_dialog( hwnd, WRP_FDS_READONLY, &result );
            return 0;
        }
        font_checks( hwnd );
        if( font_only ) return 0;
        file_checks( hwnd );
        put_line( line, append_long( append_str( append_long( append_str( line, "pm_extras_test: done " ),
                                                             n_passed ), "/" ), n_checks ) );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( int argc, char *argv[] )
{
    HMQ   hmq;
    HWND  hwndFrame, hwndClient;
    QMSG  qmsg;
    ULONG flFrameFlags = FCF_TITLEBAR | FCF_SIZEBORDER | FCF_MINMAX | FCF_SYSMENU | FCF_TASKLIST;

    show_only = argc > 1 && strcmp( argv[1], "dialog" ) == 0;
    picture_only = argc > 1 && strcmp( argv[1], "picture" ) == 0;
    font_only = argc > 1 && strcmp( argv[1], "font" ) == 0;
    hab = WinInitialize( 0 );
    if( hab == 0 ) return 1;
    hmq = WinCreateMsgQueue( hab, 0 );
    if( hmq == 0 ) return 1;
    WinRegisterClass( hab, "PMExtrasTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    hwndFrame = WinCreateStdWindow( HWND_DESKTOP, 0, &flFrameFlags, "PMExtrasTest", "Warpine's own designs",
                                    0, NULLHANDLE, 0, &hwndClient );
    if( hwndFrame == 0 ) return 1;
    WinSetWindowPos( hwndFrame, HWND_TOP, 40, 120, 480, 380, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( hwndFrame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
