/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_picbutton_test.c - push buttons with pictures under Warpine (PM
 * Reference: BS_ICON, BS_MINIICON, BS_BITMAP, BS_TEXT, BS_NOBORDER,
 * BTNCDATA)
 *
 * A frame at desktop (100, 200), 400 x 300; its client's (0, 0) is screen
 * (102, 567), screen y = 567 - client y. Five push buttons in the client,
 * each given its picture in BTNCDATA.hImage when it is made:
 *   1 "Info"  BS_ICON, the information icon, client (20, 180), 48 x 48;
 *   2 "~Warn" BS_MINIICON | BS_TEXT, the warning icon with its text below,
 *             (90, 180), 80 x 48;
 *   3 "Red"   BS_BITMAP, a 16 x 16 bit map with a red square, (190, 180),
 *             40 x 40;
 *   4 "Ask"   BS_MINIICON | BS_NOBORDER | BS_NOPOINTERFOCUS, the question
 *             icon, (250, 180), 24 x 24 (screen 364, 375 its middle);
 *   5 "Off"   BS_MINIICON, the error icon, disabled, (290, 180), 24 x 24
 *             (screen 404, 375).
 *
 * The integration test clicks button 1 (screen 146, 363), button 4 and the
 * disabled button 5, dumps the picture, and closes the window with
 * Alt+F4.
 *
 * Each check is written to stdout:
 *
 *   pm_picbutton_test: <name>: ok
 *   pm_picbutton_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_picbutton_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <string.h>

static HAB  hab;
static HWND frame, client, buttons[5];
static int  n_checks = 0;
static int  n_passed = 0;
static int  commands[6] = { 0, 0, 0, 0, 0, 0 };
static HWND focus_after_4 = (HWND)-1;
static HDC  hdcMem;
static HPS  hpsMem;
static HBITMAP hbm;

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
    char  line[160];
    char *p = append_str( append_str( line, "pm_picbutton_test: " ), what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_long( append_str( p, ": FAIL got " ), got );
        append_str( append_long( append_str( p, " want " ), want ), "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* A 16 x 16 bit map: white with a red square in it. */
static HBITMAP red_square( void )
{
    BITMAPINFOHEADER2 bmih;
    SIZEL             sizl = { 0, 0 };
    RECTL             r;
    HBITMAP           h;

    hdcMem = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    hpsMem = GpiCreatePS( hab, hdcMem, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    memset( &bmih, 0, sizeof( bmih ) );
    bmih.cbFix = sizeof( bmih );
    bmih.cx = 16;
    bmih.cy = 16;
    bmih.cPlanes = 1;
    bmih.cBitCount = 24;
    h = GpiCreateBitmap( hpsMem, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hpsMem, h );
    r.xLeft = 0; r.yBottom = 0; r.xRight = 16; r.yTop = 16;
    WinFillRect( hpsMem, &r, CLR_WHITE );
    r.xLeft = 3; r.yBottom = 3; r.xRight = 13; r.yTop = 13;
    WinFillRect( hpsMem, &r, CLR_RED );
    GpiSetBitmap( hpsMem, NULLHANDLE );
    return h;
}

/* A push button of `style` with picture `image` (BTNCDATA.hImage). */
static HWND picture_button( PSZ text, ULONG style, LHANDLE image, LONG x, LONG y, LONG cx, LONG cy, USHORT id )
{
    BTNCDATA bc;
    memset( &bc, 0, sizeof( bc ) );
    bc.cb = sizeof( bc );
    bc.hImage = image;
    return WinCreateWindow( client, WC_BUTTON, text, WS_VISIBLE | BS_PUSHBUTTON | style,
                            x, y, cx, cy, client, HWND_TOP, id, &bc, NULL );
}

static void final_checks( void )
{
    check( "the five picture buttons were made", buttons[0] && buttons[1] && buttons[2] && buttons[3] && buttons[4], TRUE );
    check( "BTNCDATA is 10 bytes (packed to 2)", sizeof( BTNCDATA ), 10 );
    check( "a click on the icon button: WM_COMMAND", commands[1], 1 );
    check( "a click on the borderless button: WM_COMMAND", commands[4], 1 );
    check( "... which took no focus (BS_NOPOINTERFOCUS)", focus_after_4 != buttons[3], TRUE );
    check( "a click on the disabled button: no WM_COMMAND", commands[5], 0 );
    check( "the others were not clicked", commands[2] + commands[3], 0 );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    case WM_COMMAND: {
        USHORT id = SHORT1FROMMP( mp1 );
        if( id >= 1 && id <= 5 ) commands[id]++;
        if( id == 4 ) focus_after_4 = WinQueryFocus( HWND_DESKTOP );
        return 0;
    }
    case WM_CLOSE:
        final_checks();
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "PicButtonTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "PicButtonTest",
                                "Picture buttons", WS_VISIBLE, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    hbm = red_square();
    buttons[0] = picture_button( "Info", BS_ICON,
                                 WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONINFORMATION, FALSE ), 20, 180, 48, 48, 1 );
    buttons[1] = picture_button( "~Warn", BS_MINIICON | BS_TEXT,
                                 WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONWARNING, FALSE ), 90, 180, 80, 48, 2 );
    buttons[2] = picture_button( "Red", BS_BITMAP, hbm, 190, 180, 40, 40, 3 );
    buttons[3] = picture_button( "Ask", BS_MINIICON | BS_NOBORDER | BS_NOPOINTERFOCUS,
                                 WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONQUESTION, FALSE ), 250, 180, 24, 24, 4 );
    buttons[4] = picture_button( "Off", BS_MINIICON,
                                 WinQuerySysPointer( HWND_DESKTOP, SPTR_ICONERROR, FALSE ), 290, 180, 24, 24, 5 );
    WinEnableWindow( buttons[4], FALSE );
    WinSetFocus( HWND_DESKTOP, client );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hpsMem );
    DevCloseDC( hdcMem );
    append_str( append_long( append_str( append_long( append_str( line, "pm_picbutton_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
