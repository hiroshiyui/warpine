/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_background_test - backgrounds of the built-in controls (ADR-0208):
 * two frames whose clients hold a background of the program's choice,
 * which their controls inherit.
 *
 * - The left frame: a dark navy PP_BACKGROUNDCOLOR. Its labels of the
 *   default colour turn white (WCAG 2.2's 4.5:1); one static text of the
 *   program's own navy (PP_FOREGROUNDCOLOR) keeps it and is outlined.
 * - The right frame: Warpine's WRP_PP_BACKGROUNDIMAGE, a tiled black and
 *   white checkerboard .BMP the sample writes itself, over which no colour
 *   reads: the labels keep their colour and are outlined. Its entry field
 *   holds a wallpaper of its own (scaled); its list box none, so it keeps
 *   its field colour.
 *
 * The checks: the attribute is set and read back whole, inherited by a
 * control (and not with QPF_NOINHERIT), the program's own foreground is
 * kept, and WinRemovePresParam removes it. Prints one ok / FAIL line per
 * check, then "pm_background_test: done <passed>/<total>"; the integration
 * test dumps the screen, counts the colours and compares a golden. It
 * ends 3 s later, or with /STAY when its session ends (the Shell's palette
 * test drops on its windows meanwhile). */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#ifndef WRP_PP_BACKGROUNDIMAGE
#define WRP_PP_BACKGROUNDIMAGE 0x7F00
#define WRP_BG_NORMAL 0
#define WRP_BG_TILED  1
#define WRP_BG_SCALED 2
#define WRP_BG_FILL   3
typedef struct _WRPBACKGROUND {
    ULONG ulMode;
    ULONG ulScale;
    CHAR  szFile[CCHMAXPATH];
} WRPBACKGROUND;
#endif

#define NAVY_DARK   0x00000040L
#define NAVY_TEXT   0x00000080L
#define ID_TIMER    1
#define CELL        4
#define PICTURE     32

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_background_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    case WM_ERASEBACKGROUND:
        /* The frame fills it: the background colour and the wallpaper. */
        return( MRFROMLONG( TRUE ) );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static void put_ulong( unsigned char *p, ULONG v )
{
    p[0] = (unsigned char)v; p[1] = (unsigned char)( v >> 8 );
    p[2] = (unsigned char)( v >> 16 ); p[3] = (unsigned char)( v >> 24 );
}

/* A PICTURE x PICTURE 24-bit .BMP of black and white CELL-pel squares. */
static int write_checkerboard( const char *path )
{
    static unsigned char file[54 + PICTURE * PICTURE * 3];
    FILE *f;
    int   x, y, ok;

    memset( file, 0, sizeof( file ) );
    file[0] = 'B'; file[1] = 'M';
    put_ulong( file + 2, sizeof( file ) );
    put_ulong( file + 10, 54 );
    put_ulong( file + 14, 40 );
    put_ulong( file + 18, PICTURE );
    put_ulong( file + 22, PICTURE );
    file[26] = 1;
    file[28] = 24;
    for( y = 0; y < PICTURE; y++ ) {
        for( x = 0; x < PICTURE; x++ ) {
            unsigned char v = ( ( x / CELL + y / CELL ) & 1 ) ? 0xFF : 0x00;
            unsigned char *p = file + 54 + ( y * PICTURE + x ) * 3;
            p[0] = p[1] = p[2] = v;
        }
    }
    if( !( f = fopen( path, "wb" ) ) ) return( 0 );
    ok = fwrite( file, sizeof( file ), 1, f ) == 1;
    fclose( f );
    return( ok );
}

/* The sample's folder as an OS/2 path, with a trailing backslash. */
static void current_folder( char *out, ULONG cb )
{
    ULONG disk, map, len = cb - 4;
    DosQueryCurrentDisk( &disk, &map );
    out[0] = (char)( 'A' + disk - 1 ); out[1] = ':'; out[2] = '\\';
    DosQueryCurrentDir( 0, (PBYTE)out + 3, &len );
    if( strlen( out ) > 3 ) strcat( out, "\\" );
}

static ULONG background_len( const WRPBACKGROUND *bg )
{
    return( 2 * sizeof( ULONG ) + strlen( bg->szFile ) + 1 );
}

static HWND control( HWND client, PCSZ cls, PCSZ text, ULONG style, LONG x, LONG y, LONG cx, LONG cy, ULONG id )
{
    return( WinCreateWindow( client, cls, text, WS_VISIBLE | style, x, y, cx, cy, client, HWND_TOP, id, NULL, NULL ) );
}

/* The controls of one frame: labels, buttons, fields. */
static HWND controls( HWND client, HWND *entry, HWND *list )
{
    HWND label;
    label = control( client, WC_STATIC, "A label", SS_TEXT | DT_LEFT, 10, 190, 160, 18, 10 );
    control( client, WC_BUTTON, "A check box", BS_AUTOCHECKBOX, 10, 165, 160, 20, 11 );
    control( client, WC_BUTTON, "A radio button", BS_AUTORADIOBUTTON, 10, 140, 160, 20, 12 );
    control( client, WC_STATIC, "A group", SS_GROUPBOX, 180, 130, 140, 80, 13 );
    control( client, WC_BUTTON, "Push", BS_PUSHBUTTON, 200, 150, 80, 26, 14 );
    *entry = control( client, WC_ENTRYFIELD, "An entry field", ES_MARGIN, 12, 100, 150, 20, 15 );
    *list = control( client, WC_LISTBOX, "", 0, 180, 10, 140, 100, 16 );
    WinSendMsg( *list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "First" ) );
    WinSendMsg( *list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Second" ) );
    control( client, WC_STATIC, "Navy of its own", SS_TEXT | DT_LEFT, 10, 60, 160, 18, 17 );
    control( client, WC_SCROLLBAR, "", SBS_HORZ, 10, 20, 150, 16, 18 );
    return( label );
}

int main( int argc, char **argv )
{
    HAB           hab = WinInitialize( 0 );
    HMQ           hmq = WinCreateMsgQueue( hab, 0 );
    ULONG         fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    HWND          frame1, frame2, client1, client2, label1, label2, entry1, entry2, list1, list2, own;
    WRPBACKGROUND bg, back;
    ULONG         id, rgb, len;
    char          folder[CCHMAXPATH], path[CCHMAXPATH];
    QMSG          qmsg;

    WinRegisterClass( hab, "Background", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame1 = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "Background", "A colour", 0, NULLHANDLE, 1, &client1 );
    frame2 = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "Background", "A wallpaper", 0, NULLHANDLE, 2, &client2 );

    /* The left frame: a dark navy background. */
    rgb = NAVY_DARK;
    check( "PP_BACKGROUNDCOLOR on the client", WinSetPresParam( client1, PP_BACKGROUNDCOLOR, sizeof( rgb ), &rgb ) );
    label1 = controls( client1, &entry1, &list1 );
    own = WinWindowFromID( client1, 17 );
    rgb = NAVY_TEXT;
    check( "the program's own navy text", WinSetPresParam( own, PP_FOREGROUNDCOLOR, sizeof( rgb ), &rgb ) );

    /* The right frame: a tiled checkerboard. */
    current_folder( folder, sizeof( folder ) );
    strcpy( path, folder );
    strcat( path, "CHECKERS.BMP" );
    check( "the checkerboard written", write_checkerboard( path ) );
    memset( &bg, 0, sizeof( bg ) );
    bg.ulMode = WRP_BG_TILED;
    bg.ulScale = 1;
    strcpy( bg.szFile, path );
    check( "WRP_PP_BACKGROUNDIMAGE on the client",
           WinSetPresParam( client2, WRP_PP_BACKGROUNDIMAGE, background_len( &bg ), &bg ) );
    memset( &back, 0, sizeof( back ) );
    len = WinQueryPresParam( client2, WRP_PP_BACKGROUNDIMAGE, 0, &id, sizeof( back ), &back, QPF_NOINHERIT );
    check( "  read back whole", len == background_len( &bg ) && id == WRP_PP_BACKGROUNDIMAGE
                               && back.ulMode == WRP_BG_TILED && strcmp( back.szFile, path ) == 0 );
    label2 = controls( client2, &entry2, &list2 );
    check( "  inherited by a label",
           WinQueryPresParam( label2, WRP_PP_BACKGROUNDIMAGE, 0, &id, sizeof( back ), &back, 0 ) == len );
    check( "  not with QPF_NOINHERIT",
           WinQueryPresParam( label2, WRP_PP_BACKGROUNDIMAGE, 0, &id, sizeof( back ), &back, QPF_NOINHERIT ) == 0 );
    bg.ulMode = WRP_BG_SCALED;
    bg.ulScale = 2;
    check( "the entry field's own, scaled",
           WinSetPresParam( entry2, WRP_PP_BACKGROUNDIMAGE, background_len( &bg ), &bg ) );

    WinSetWindowPos( frame1, HWND_TOP, 20, 120, 340, 260, SWP_MOVE | SWP_SIZE | SWP_SHOW );
    WinSetWindowPos( frame2, HWND_TOP, 380, 120, 340, 260, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );

    /* Painted, the program's own colour is still its own. */
    WinUpdateWindow( frame1 );
    rgb = 0;
    check( "the navy text kept",
           WinQueryPresParam( own, PP_FOREGROUNDCOLOR, 0, &id, sizeof( rgb ), &rgb, QPF_NOINHERIT ) == sizeof( rgb )
           && rgb == NAVY_TEXT );

    /* Removed from a window of its own, the attribute is gone. */
    check( "WinRemovePresParam", WinRemovePresParam( entry1, PP_FOREGROUNDCOLOR ) == FALSE
           && WinSetPresParam( entry1, WRP_PP_BACKGROUNDIMAGE, background_len( &bg ), &bg )
           && WinRemovePresParam( entry1, WRP_PP_BACKGROUNDIMAGE )
           && WinQueryPresParam( entry1, WRP_PP_BACKGROUNDIMAGE, 0, &id, sizeof( back ), &back, QPF_NOINHERIT ) == 0 );

    (void)label1; (void)list1; (void)list2;
    printf( "pm_background_test: done %d/%d\n", passed, total );
    fflush( stdout );
    if( argc < 2 || strcmp( argv[1], "/STAY" ) != 0 ) WinStartTimer( hab, client2, ID_TIMER, 3000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame2 );
    WinDestroyWindow( frame1 );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
