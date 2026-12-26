/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * palette.c - the Workplace Shell's Color Palette and Wallpaper Palette
 * (ADR-0208; Warpine's own design, unverified: OS/2's palette objects'
 * settings and protocol are not public).
 *
 * A palette is a window of swatches, each a colour or a picture with its
 * name under it (WCAG 2.2 SC 1.4.1: never colour alone). A swatch is
 * dragged (mouse button 2) onto any window, of any program: Warpine gives
 * the window a background colour (with Ctrl, the colour of its text) or a
 * wallpaper, and keeps it for that program (WrpPM:PresParams). "Default"
 * removes the window's own. Without a mouse (SC 2.1.1) the arrow keys
 * choose a swatch, and Enter or Apply to... lists the other programs'
 * windows on the desktop and posts the choice to the one picked (its
 * client, WM_WRPAPPLYPALETTE). The swatch
 * chosen is ringed in a frame of black and white (SC 2.4.7: seen on any
 * background).
 *
 * The Color Palette shows each colour's contrast against white and black
 * text (SC 1.4.3: 4.5:1 for text), its sample in the better of the two;
 * a swatch is changed by typing #RRGGBB and Change. The Wallpaper Palette
 * lists the pictures of C:\WARPINE\WALLPAPERS and C:\OS2\BITMAP (PNG and
 * .BMP), drawn by Warpine as their swatches, a mode for the drop (centred,
 * tiled, scaled, filling) and Add... for another. Both keep their swatches
 * in the user profile (WrpWPS:Palette).
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_WINSWITCHLIST
#define INCL_WINSTDDLGS
#include <os2.h>
#include <os2/warpine.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "palette.h"
#include "../common/texts.h"

/* Their panels in WPHELP.HLP (assets/help/wphelp.ipf). */
#define PANEL_COLORS     150
#define PANEL_WALLPAPERS 160

#define PAL_CLASS    "WrpPalette"
#define MAX_ITEMS    48
#define POSTED_KEPT  8   /* Apply to's strings kept until later applies (apply_to) */
#define COLS         8
#define CELL_CX      96
#define CELL_CY      84
#define SWATCH_CX    80
#define SWATCH_CY    44
#define MARGIN       8
#define BAR_CY       64
#define LINE_CY      14
#define RING         3
#define ID_APPLY     10
#define ID_TEXTCLR   11
#define ID_HEX       12
#define ID_CHANGE    13
#define ID_ADD       14
#define ID_MODE      20   /* 20 to 23: WRP_BG_NORMAL to WRP_BG_FILL */
#define ID_THUMB     100  /* + the item */
#define PROFILE_APP  "WrpWPS:Palette"
#define WALLPAPER_DIR "C:\\WARPINE\\WALLPAPERS"
#define BITMAP_DIR    "C:\\OS2\\BITMAP"
#define RGB_WHITE    0xFFFFFFL
#define RGB_BLACK    0x000000L
/* WCAG 2.2's minimum contrast for text, as a ratio times 100. */
#define TEXT_RATIO   450

typedef struct {
    char  name[CCHMAXPATH];
    char  path[CCHMAXPATH];
    ULONG rgb;
    BOOL  dflt;
    HWND  thumb;
} Item;

typedef struct {
    BOOL  wallpaper;
    HWND  frame, client;
    Item  items[MAX_ITEMS];
    ULONG n, sel, mode;
    /* Apply to's strings, the last POSTED_KEPT: each is freed only when
       POSTED_KEPT more were posted after it, so a slow target has read it
       first (each apply goes through the Apply to dialog). */
    HSTR  posted[POSTED_KEPT];
    ULONG next_post;
} Palette;

static Palette pals[2];

/* The named colours (CSS's names, after OS/2's sixteen and a few more). */
static const struct { int name; ULONG rgb; } named[] = {
    { T_WHITE, 0xFFFFFF }, { T_SILVER, 0xC0C0C0 }, { T_GREY, 0x808080 }, { T_DARK_GREY, 0x404040 },
    { T_BLACK, 0x000000 }, { T_NAVY, 0x000080 }, { T_BLUE, 0x0000FF }, { T_TEAL, 0x008080 },
    { T_CYAN, 0x00FFFF }, { T_DARK_GREEN, 0x006400 }, { T_GREEN, 0x00C000 }, { T_OLIVE, 0x808000 },
    { T_YELLOW, 0xFFFF00 }, { T_ORANGE, 0xFFA500 }, { T_BROWN, 0x8B4513 }, { T_MAROON, 0x800000 },
    { T_RED, 0xFF0000 }, { T_PURPLE, 0x800080 }, { T_MAGENTA, 0xFF00FF }, { T_PALE_BLUE, 0xA6CAF0 },
    { T_WARP_GREY, 0xCCCCCC }, { T_SKY_BLUE, 0x87CEEB }, { T_BEIGE, 0xF5F5DC }
};
#define N_NAMED ( sizeof( named ) / sizeof( named[0] ) )

/* sRGB's linear values of each channel byte, times 10000 (WCAG 2.2's
 * relative luminance; generated from its formula). */
static const unsigned short lin[256] = {
        0,     3,     6,     9,    12,    15,    18,    21,    24,    27,    30,    33,    37,    40,    44,    48,
       52,    56,    60,    65,    70,    75,    80,    86,    91,    97,   103,   110,   116,   123,   130,   137,
      144,   152,   160,   168,   176,   185,   194,   203,   212,   222,   232,   242,   252,   262,   273,   284,
      296,   307,   319,   331,   343,   356,   369,   382,   395,   409,   423,   437,   452,   467,   482,   497,
      513,   529,   545,   561,   578,   595,   612,   630,   648,   666,   685,   704,   723,   742,   762,   782,
      802,   823,   844,   865,   887,   908,   931,   953,   976,   999,  1022,  1046,  1070,  1095,  1119,  1144,
     1170,  1195,  1221,  1248,  1274,  1301,  1329,  1356,  1384,  1413,  1441,  1470,  1500,  1529,  1559,  1590,
     1620,  1651,  1683,  1714,  1746,  1779,  1812,  1845,  1878,  1912,  1946,  1981,  2016,  2051,  2086,  2122,
     2159,  2195,  2232,  2270,  2307,  2346,  2384,  2423,  2462,  2502,  2542,  2582,  2623,  2664,  2705,  2747,
     2789,  2831,  2874,  2918,  2961,  3005,  3050,  3095,  3140,  3185,  3231,  3278,  3325,  3372,  3419,  3467,
     3515,  3564,  3613,  3663,  3712,  3763,  3813,  3864,  3916,  3968,  4020,  4072,  4125,  4179,  4233,  4287,
     4342,  4397,  4452,  4508,  4564,  4621,  4678,  4735,  4793,  4851,  4910,  4969,  5029,  5089,  5149,  5210,
     5271,  5333,  5395,  5457,  5520,  5583,  5647,  5711,  5776,  5841,  5906,  5972,  6038,  6105,  6172,  6240,
     6308,  6376,  6445,  6514,  6584,  6654,  6724,  6795,  6867,  6939,  7011,  7084,  7157,  7231,  7305,  7379,
     7454,  7529,  7605,  7682,  7758,  7835,  7913,  7991,  8070,  8148,  8228,  8308,  8388,  8469,  8550,  8632,
     8714,  8796,  8879,  8963,  9047,  9131,  9216,  9301,  9387,  9473,  9560,  9647,  9734,  9823,  9911, 10000,
};

/* The relative luminance of 0xRRGGBB, times 10000. */
static ULONG luminance( ULONG rgb )
{
    return( ( 2126UL * lin[( rgb >> 16 ) & 0xFF] + 7152UL * lin[( rgb >> 8 ) & 0xFF] + 722UL * lin[rgb & 0xFF] ) / 10000 );
}

/* The contrast ratio of two colours, times 100. */
static ULONG ratio( ULONG a, ULONG b )
{
    ULONG la = luminance( a ) + 500, lb = luminance( b ) + 500;
    return( la > lb ? la * 100 / lb : lb * 100 / la );
}

static Palette *palette_of( HWND hwnd )
{
    return( hwnd == pals[1].client || hwnd == pals[1].frame ? &pals[1] : &pals[0] );
}

static void set_name_of_colour( Item *it )
{
    ULONG i;
    for( i = 0; i < N_NAMED; i++ ) if( named[i].rgb == it->rgb ) { strcpy( it->name, app_text( named[i].name ) ); return; }
    sprintf( it->name, "#%06lX", (unsigned long)it->rgb );
}

/* -- The swatches -- */

static void read_colours( Palette *p )
{
    ULONG saved[MAX_ITEMS - 1], cb = sizeof( saved ), i, n;
    p->n = 0;
    memset( &p->items[0], 0, sizeof( Item ) );
    strcpy( p->items[0].name, T( DEFAULT ) );
    p->items[0].dflt = TRUE;
    p->n = 1;
    if( PrfQueryProfileData( HINI_USERPROFILE, PROFILE_APP, "Colors", saved, &cb ) && cb >= sizeof( ULONG ) ) {
        n = cb / sizeof( ULONG );
        for( i = 0; i < n && p->n < MAX_ITEMS; i++ ) {
            memset( &p->items[p->n], 0, sizeof( Item ) );
            p->items[p->n].rgb = saved[i] & 0xFFFFFF;
            set_name_of_colour( &p->items[p->n++] );
        }
        return;
    }
    for( i = 0; i < N_NAMED && p->n < MAX_ITEMS; i++ ) {
        memset( &p->items[p->n], 0, sizeof( Item ) );
        p->items[p->n].rgb = named[i].rgb;
        strcpy( p->items[p->n++].name, app_text( named[i].name ) );
    }
}

static void save_colours( Palette *p )
{
    ULONG saved[MAX_ITEMS], i, n = 0;
    for( i = 1; i < p->n; i++ ) saved[n++] = p->items[i].rgb;
    PrfWriteProfileData( HINI_USERPROFILE, PROFILE_APP, "Colors", saved, n * sizeof( ULONG ) );
}

static BOOL picture_name( const char *name )
{
    const char *dot = strrchr( name, '.' );
    return( dot && ( stricmp( dot, ".PNG" ) == 0 || stricmp( dot, ".BMP" ) == 0 ) );
}

static void add_picture( Palette *p, const char *path )
{
    const char *base = strrchr( path, '\\' );
    ULONG       i;
    if( p->n >= MAX_ITEMS || strlen( path ) >= CCHMAXPATH ) return;
    for( i = 1; i < p->n; i++ ) if( stricmp( p->items[i].path, path ) == 0 ) return;
    memset( &p->items[p->n], 0, sizeof( Item ) );
    strcpy( p->items[p->n].path, path );
    strcpy( p->items[p->n].name, base ? base + 1 : path );
    /* The name without its extension, which fits the cell. */
    {
        char *dot = strrchr( p->items[p->n].name, '.' );
        if( dot && dot != p->items[p->n].name ) *dot = '\0';
    }
    p->n++;
}

/* A folder's pictures, in order of their names. */
static int by_path( const void *a, const void *b )
{
    return( stricmp( ( (const Item *)a )->path, ( (const Item *)b )->path ) );
}

static void add_folder( Palette *p, const char *dir )
{
    char         pattern[CCHMAXPATH], path[CCHMAXPATH];
    HDIR         h = HDIR_CREATE;
    FILEFINDBUF3 f;
    ULONG        count = 1, first = p->n;
    snprintf( pattern, sizeof( pattern ), "%s\\*", dir );
    if( DosFindFirst( pattern, &h, FILE_NORMAL | FILE_READONLY, &f, sizeof( f ), &count, FIL_STANDARD ) != NO_ERROR ) return;
    do {
        if( picture_name( f.achName ) ) {
            snprintf( path, sizeof( path ), "%s\\%s", dir, f.achName );
            add_picture( p, path );
        }
        count = 1;
    } while( p->n < MAX_ITEMS && DosFindNext( h, &f, sizeof( f ), &count ) == NO_ERROR );
    DosFindClose( h );
    qsort( &p->items[first], p->n - first, sizeof( Item ), by_path );
}

static void read_pictures( Palette *p )
{
    char  added[MAX_ITEMS * 64], *at;
    ULONG cb = sizeof( added ) - 1;
    memset( &p->items[0], 0, sizeof( Item ) );
    strcpy( p->items[0].name, T( DEFAULT ) );
    p->items[0].dflt = TRUE;
    p->n = 1;
    add_folder( p, WALLPAPER_DIR );
    add_folder( p, BITMAP_DIR );
    /* Those added (Add...), NUL-separated. */
    if( PrfQueryProfileData( HINI_USERPROFILE, PROFILE_APP, "Wallpapers", added, &cb ) ) {
        added[cb] = '\0';
        for( at = added; at < added + cb && *at; at += strlen( at ) + 1 ) add_picture( p, at );
    }
}

static void save_added( Palette *p, const char *path )
{
    char  added[MAX_ITEMS * 64];
    ULONG cb = sizeof( added ) - CCHMAXPATH - 1;
    if( !PrfQueryProfileData( HINI_USERPROFILE, PROFILE_APP, "Wallpapers", added, &cb ) ) cb = 0;
    if( cb + strlen( path ) + 1 > sizeof( added ) ) return;
    strcpy( added + cb, path );
    PrfWriteProfileData( HINI_USERPROFILE, PROFILE_APP, "Wallpapers", added, cb + strlen( path ) + 1 );
    (void)p;
}

/* -- Layout and drawing -- */

static void cell_rect( Palette *p, ULONG i, RECTL *r )
{
    RECTL c;
    WinQueryWindowRect( p->client, &c );
    r->xLeft = MARGIN + (LONG)( i % COLS ) * CELL_CX;
    r->yTop = c.yTop - MARGIN - (LONG)( i / COLS ) * CELL_CY;
    r->xRight = r->xLeft + CELL_CX;
    r->yBottom = r->yTop - CELL_CY;
}

static void swatch_rect( Palette *p, ULONG i, RECTL *r )
{
    cell_rect( p, i, r );
    r->xLeft += ( CELL_CX - SWATCH_CX ) / 2;
    r->xRight = r->xLeft + SWATCH_CX;
    r->yTop -= RING + 2;
    r->yBottom = r->yTop - SWATCH_CY;
}

static LONG item_at( Palette *p, LONG x, LONG y )
{
    ULONG i;
    RECTL r;
    for( i = 0; i < p->n; i++ ) {
        cell_rect( p, i, &r );
        if( x >= r.xLeft && x < r.xRight && y >= r.yBottom && y < r.yTop ) return( (LONG)i );
    }
    return( -1 );
}

static void fill( HPS hps, LONG l, LONG b, LONG r, LONG t, ULONG rgb )
{
    RECTL rc;
    rc.xLeft = l; rc.yBottom = b; rc.xRight = r; rc.yTop = t;
    WinFillRect( hps, &rc, (LONG)rgb );
}

/* A frame  10:06:59 up 2 days,  3:25,  1 user,  load average: 1.11, 1.59, 1.98
USER     TTY      FROM             LOGIN@   IDLE   JCPU   PCPU  WHAT
yhh      tty1     -                火06    2days  0.08s  0.08s /usr/bin/startplasma-wayland pels wide just outside . */
static void ring( HPS hps, const RECTL *r, LONG w, ULONG rgb )
{
    fill( hps, r->xLeft - w, r->yBottom - w, r->xRight + w, r->yBottom, rgb );
    fill( hps, r->xLeft - w, r->yTop, r->xRight + w, r->yTop + w, rgb );
    fill( hps, r->xLeft - w, r->yBottom, r->xLeft, r->yTop, rgb );
    fill( hps, r->xRight, r->yBottom, r->xRight + w, r->yTop, rgb );
}

static void text_line( HPS hps, const RECTL *cell, LONG top, const char *text, ULONG rgb )
{
    RECTL r = *cell;
    r.yTop = top;
    r.yBottom = top - LINE_CY;
    WinDrawText( hps, -1, (PCH)text, &r, (LONG)rgb, 0, DT_CENTER | DT_VCENTER );
}

static void paint( Palette *p )
{
    RECTL  all, cell, sw;
    HPS    hps = WinBeginPaint( p->client, NULLHANDLE, &all );
    ULONG  face = (ULONG)WinQuerySysColor( HWND_DESKTOP, SYSCLR_DIALOGBACKGROUND, 0 ) & 0xFFFFFF;
    ULONG  ink = (ULONG)WinQuerySysColor( HWND_DESKTOP, SYSCLR_WINDOWTEXT, 0 ) & 0xFFFFFF, i;
    char   line[96];
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    WinQueryWindowRect( p->client, &all );
    WinFillRect( hps, &all, (LONG)face );
    for( i = 0; i < p->n; i++ ) {
        Item *it = &p->items[i];
        cell_rect( p, i, &cell );
        swatch_rect( p, i, &sw );
        if( it->dflt ) {
            /* The window's own attribute removed: a face with a cross. */
            POINTL a, b;
            WinFillRect( hps, &sw, (LONG)RGB_WHITE );
            GpiSetColor( hps, (LONG)RGB_BLACK );
            a.x = sw.xLeft; a.y = sw.yBottom; b.x = sw.xRight - 1; b.y = sw.yTop - 1;
            GpiMove( hps, &a ); GpiLine( hps, &b );
            a.y = sw.yTop - 1; b.y = sw.yBottom;
            GpiMove( hps, &a ); GpiLine( hps, &b );
        } else if( !p->wallpaper ) {
            ULONG white = ratio( it->rgb, RGB_WHITE ), black = ratio( it->rgb, RGB_BLACK );
            ULONG best = white >= black ? RGB_WHITE : RGB_BLACK, r = white >= black ? white : black;
            RECTL t = sw;
            WinFillRect( hps, &sw, (LONG)it->rgb );
            WinDrawText( hps, -1, (PCH)"Aa", &t, (LONG)best, 0, DT_CENTER | DT_VCENTER );
            /* Its contrast with the better text colour, and whether it
             * meets WCAG's 4.5:1 for text. */
            snprintf( line, sizeof( line ), r >= TEXT_RATIO ? T( RATIO ) : T( RATIO_LARGE ), best == RGB_WHITE ? T( WHITE ) : T( BLACK ),
                      (unsigned long)( r / 100 ), (unsigned long)( ( r % 100 ) / 10 ) );
            text_line( hps, &cell, sw.yBottom - LINE_CY - 2, line, ink );
        }
        ring( hps, &sw, 1, ink );
        text_line( hps, &cell, sw.yBottom - 2, it->name, ink );
        if( i == p->sel ) {
            /* Black inside white: visible on any face (SC 2.4.7). */
            RECTL in = sw;
            in.xLeft -= 1; in.yBottom -= 1; in.xRight += 1; in.yTop += 1;
            ring( hps, &in, 2, RGB_BLACK );
            in.xLeft -= 2; in.yBottom -= 2; in.xRight += 2; in.yTop += 2;
            ring( hps, &in, 1, RGB_WHITE );
        }
    }
    WinEndPaint( hps );
}

static void place_thumbs( Palette *p )
{
    ULONG i;
    RECTL r;
    for( i = 0; i < p->n; i++ ) {
        Item *it = &p->items[i];
        if( !it->path[0] ) continue;
        swatch_rect( p, i, &r );
        if( !it->thumb ) {
            WRPBACKGROUND bg;
            /* An empty static text: Warpine draws its picture behind it
             * (WRP_PP_BACKGROUNDIMAGE), and the pointer passes through it to
             * the palette, for clicks and drags. */
            it->thumb = WinCreateWindow( p->client, WC_STATIC, "", WS_VISIBLE | SS_TEXT, 0, 0, 0, 0, p->client, HWND_TOP,
                                         ID_THUMB + i, NULL, NULL );
            if( !it->thumb ) continue;
            bg.ulMode = WRP_BG_FILL;
            bg.ulScale = 1;
            strcpy( bg.szFile, it->path );
            WinSetPresParam( it->thumb, WRP_PP_BACKGROUNDIMAGE, WRPBACKGROUND_SIZE( bg.szFile ), &bg );
        }
        WinSetWindowPos( it->thumb, HWND_TOP, r.xLeft, r.yBottom, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_MOVE | SWP_SIZE );
    }
}

/* -- What a swatch gives -- */

/* The item as a drag's source name and its format. */
static const char *item_value( Palette *p, Item *it, char *out, ULONG cb )
{
    if( it->dflt ) snprintf( out, cb, "DEFAULT" );
    else if( !p->wallpaper ) snprintf( out, cb, "#%06lX", (unsigned long)it->rgb );
    else snprintf( out, cb, "%lu,1,%s", (unsigned long)p->mode, it->path );
    return( p->wallpaper ? WRP_DRF_WALLPAPER : WRP_DRF_COLOR );
}

static void begin_drag( Palette *p, LONG at )
{
    PDRAGINFO pdi;
    DRAGITEM  item;
    DRAGIMAGE img;
    char      value[CCHMAXPATH + 16], rmf[64];
    const char *format;
    if( at < 0 ) return;
    p->sel = (ULONG)at;
    WinInvalidateRect( p->client, NULL, TRUE );
    format = item_value( p, &p->items[at], value, sizeof( value ) );
    if( !( pdi = DrgAllocDraginfo( 1 ) ) ) return;
    snprintf( rmf, sizeof( rmf ), "<%s,%s>", WRP_DRM_PRESPARAM, format );
    memset( &item, 0, sizeof( item ) );
    item.hwndItem = p->client;
    item.ulItemID = (ULONG)at + 1;
    item.hstrType = DrgAddStrHandle( "Unknown" );
    item.hstrRMF = DrgAddStrHandle( rmf );
    item.hstrContainerName = DrgAddStrHandle( p->wallpaper ? "Wallpaper Palette" : "Color Palette" );
    item.hstrSourceName = DrgAddStrHandle( value );
    item.hstrTargetName = DrgAddStrHandle( value );
    /* Copyable: Ctrl colours the text. */
    item.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
    DrgSetDragitem( pdi, &item, sizeof( item ), 0 );
    memset( &img, 0, sizeof( img ) );
    img.cb = sizeof( img );
    img.hImage = WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE );
    img.fl = DRG_ICON;
    DrgDrag( p->client, pdi, &img, 1, VK_ENDDRAG, NULL );
    DrgDeleteDraginfoStrHandles( pdi );
    DrgFreeDraginfo( pdi );
}

/* -- Apply to... (the keyboard's way) -- */

#define MAX_TARGETS 64
static HWND targets[MAX_TARGETS];

static MRESULT EXPENTRY apply_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG ) {
        Palette *p = (Palette *)PVOIDFROMMP( mp2 );
        HENUM    e = WinBeginEnumWindows( HWND_DESKTOP );
        HWND     w;
        ULONG    k = 0;
        PID      me, pid;
        TID      tid;
        char     title[MAXNAMEL + 1];
        WinQueryWindowProcess( p->frame, &me, &tid );
        /* The session's windows on the desktop, top first, with a title:
         * those of other programs (a window list entry or not). */
        while( k < MAX_TARGETS && ( w = WinGetNextWindow( e ) ) != NULLHANDLE ) {
            if( !WinIsWindowVisible( w ) || !WinQueryWindowProcess( w, &pid, &tid ) || pid == me ) continue;
            if( WinQueryWindowText( w, sizeof( title ), title ) <= 0 ) continue;
            targets[k++] = w;
            WinSendDlgItemMsg( hwnd, IDD_AT_LIST, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( title ) );
        }
        WinEndEnumWindows( e );
        {
            /* Over the palette's middle. */
            SWP pal, dlg;
            if( WinQueryWindowPos( p->frame, &pal ) && WinQueryWindowPos( hwnd, &dlg ) )
                WinSetWindowPos( hwnd, HWND_TOP, pal.x + ( pal.cx - dlg.cx ) / 2, pal.y + ( pal.cy - dlg.cy ) / 2, 0, 0, SWP_MOVE );
        }
        if( k ) WinSendDlgItemMsg( hwnd, IDD_AT_LIST, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
        WinEnableWindow( WinWindowFromID( hwnd, IDD_AT_TEXT ), !p->wallpaper );
        if( !p->wallpaper && WinQueryButtonCheckstate( p->client, ID_TEXTCLR ) )
            WinCheckButton( hwnd, IDD_AT_TEXT, 1 );
        WinSetFocus( HWND_DESKTOP, WinWindowFromID( hwnd, IDD_AT_LIST ) );
        return( (MRESULT)TRUE );
    }
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == IDD_AT_APPLY ) {
        SHORT at = SHORT1FROMMR( WinSendDlgItemMsg( hwnd, IDD_AT_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        BOOL  text = WinQueryButtonCheckstate( hwnd, IDD_AT_TEXT ) != 0;
        WinDismissDlg( hwnd, at < 0 ? 0 : (ULONG)( at + 1 ) | ( text ? 0x10000UL : 0 ) );
        return( 0 );
    }
    if( msg == WM_CONTROL && SHORT1FROMMP( mp1 ) == IDD_AT_LIST && SHORT2FROMMP( mp1 ) == LN_ENTER ) {
        WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( IDD_AT_APPLY ), 0 );
        return( 0 );
    }
    return( WinDefDlgProc( hwnd, msg, mp1, mp2 ) );
}

/* Free every string Apply to posted (the palette closes). */
static void free_posted( Palette *p )
{
    ULONG i;
    for( i = 0; i < POSTED_KEPT; i++ ) {
        if( p->posted[i] ) DrgDeleteStrHandle( p->posted[i] );
        p->posted[i] = 0;
    }
}

static void apply_to( Palette *p )
{
    HSTR *slot;
    ULONG got = WinDlgBox( HWND_DESKTOP, p->frame, apply_proc, NULLHANDLE, ID_APPLYTO, p );
    ULONG at = got & 0xFFFF;
    char  value[CCHMAXPATH + 16], text[CCHMAXPATH + 40];
    const char *format;
    if( got == DID_ERROR || !at || at > MAX_TARGETS || p->sel >= p->n ) return;
    format = item_value( p, &p->items[p->sel], value, sizeof( value ) );
    snprintf( text, sizeof( text ), "%s|%s", format, value );
    slot = &p->posted[p->next_post];
    p->next_post = ( p->next_post + 1 ) % POSTED_KEPT;
    if( *slot ) DrgDeleteStrHandle( *slot );
    *slot = DrgAddStrHandle( text );
    /* To a frame: Warpine gives it to its client. */
    if( *slot ) WinPostMsg( targets[at - 1], WM_WRPAPPLYPALETTE, MPFROMLONG( *slot ),
                            MPFROMLONG( ( got & 0x10000UL ) ? WRP_PALETTE_FOREGROUND : 0 ) );
}

/* -- The window -- */

static void show_hex( Palette *p )
{
    char hex[16] = "";
    if( p->wallpaper ) return;
    if( p->sel < p->n && !p->items[p->sel].dflt ) sprintf( hex, "#%06lX", (unsigned long)p->items[p->sel].rgb );
    WinSetDlgItemText( p->client, ID_HEX, hex );
}

static void select_item( Palette *p, LONG at )
{
    if( at < 0 || (ULONG)at >= p->n ) return;
    p->sel = (ULONG)at;
    show_hex( p );
    WinInvalidateRect( p->client, NULL, TRUE );
}

static void change_colour( Palette *p )
{
    char  hex[16];
    char *end;
    ULONG rgb;
    WinQueryDlgItemText( p->client, ID_HEX, sizeof( hex ), hex );
    if( hex[0] != '#' || strlen( hex ) != 7 || p->sel >= p->n || p->items[p->sel].dflt ) { WinAlarm( HWND_DESKTOP, WA_ERROR ); return; }
    rgb = strtoul( hex + 1, &end, 16 );
    if( *end ) { WinAlarm( HWND_DESKTOP, WA_ERROR ); return; }
    p->items[p->sel].rgb = rgb;
    set_name_of_colour( &p->items[p->sel] );
    save_colours( p );
    WinInvalidateRect( p->client, NULL, TRUE );
}

static void add_wallpaper( Palette *p )
{
    FILEDLG fd;
    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.fl = FDS_OPEN_DIALOG | FDS_CENTER;
    fd.pszTitle = (PSZ)T( ADD_WALLPAPER );
    strcpy( fd.szFullFile, "C:\\*.PNG" );
    if( !WinFileDlg( HWND_DESKTOP, p->frame, &fd ) || fd.lReturn != DID_OK ) return;
    if( !picture_name( fd.szFullFile ) ) { WinAlarm( HWND_DESKTOP, WA_ERROR ); return; }
    add_picture( p, fd.szFullFile );
    save_added( p, fd.szFullFile );
    place_thumbs( p );
    select_item( p, (LONG)p->n - 1 );
}

static HWND control( Palette *p, PCSZ cls, PCSZ text, ULONG style, LONG x, LONG y, LONG cx, LONG cy, ULONG id )
{
    return( WinCreateWindow( p->client, cls, text, WS_VISIBLE | WS_TABSTOP | style, x, y, cx, cy, p->client, HWND_TOP,
                             id, NULL, NULL ) );
}

static void make_controls( Palette *p )
{
    if( p->wallpaper ) {
        static const int modes[] = { T_CENTRED, T_TILED, T_SCALED, T_FILL };
        ULONG i;
        for( i = 0; i < 4; i++ )
            control( p, WC_BUTTON, app_text( modes[i] ), BS_AUTORADIOBUTTON | ( i == 0 ? WS_GROUP : 0 ), MARGIN + (LONG)i * 84, 36, 80, 18, ID_MODE + i );
        WinCheckButton( p->client, ID_MODE + WRP_BG_FILL, 1 );
        control( p, WC_BUTTON, T( ADD ), BS_PUSHBUTTON | WS_GROUP, MARGIN, 8, 80, 22, ID_ADD );
    } else {
        control( p, WC_BUTTON, T( FOR_TEXT ), BS_AUTOCHECKBOX | WS_GROUP, MARGIN, 36, 260, 18, ID_TEXTCLR );
        control( p, WC_ENTRYFIELD, "", ES_MARGIN | WS_GROUP, MARGIN + 2, 10, 80, 18, ID_HEX );
        WinSendDlgItemMsg( p->client, ID_HEX, EM_SETTEXTLIMIT, MPFROMSHORT( 7 ), 0 );
        control( p, WC_BUTTON, T( CHANGE ), BS_PUSHBUTTON, MARGIN + 92, 8, 80, 22, ID_CHANGE );
    }
    control( p, WC_BUTTON, T( APPLY_TO ), BS_PUSHBUTTON, MARGIN + 92 * 2, 8, 96, 22, ID_APPLY );
}

/* F1: the palette's panel of Warpine's WPHELP.HLP, in a help instance
 * made on first use (the Shell's other windows have none). */
static void show_help( Palette *p )
{
    static HWND help;
    if( !help || !WinIsWindow( WinQueryAnchorBlock( HWND_DESKTOP ), help ) ) {
        HELPINIT hi;
        memset( &hi, 0, sizeof( hi ) );
        hi.cb = sizeof( hi );
        hi.pszHelpWindowTitle = (PSZ)T( HELP );
        hi.pszHelpLibraryName = (PSZ)"WPHELP.HLP";
        help = WinCreateHelpInstance( WinQueryAnchorBlock( HWND_DESKTOP ), &hi );
        if( !help ) return;
    }
    WinSendMsg( help, HM_DISPLAY_HELP, MPFROMLONG( p->wallpaper ? PANEL_WALLPAPERS : PANEL_COLORS ),
                MPFROMSHORT( HM_RESOURCEID ) );
}

static MRESULT EXPENTRY pal_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    Palette *p = palette_of( hwnd );
    switch( msg ) {
    case WM_PAINT:
        paint( p );
        return( 0 );
    case WM_SIZE:
        place_thumbs( p );
        return( 0 );
    case WM_BUTTON1DOWN:
        select_item( p, item_at( p, SHORT1FROMMP( mp1 ), SHORT2FROMMP( mp1 ) ) );
        WinSetFocus( HWND_DESKTOP, hwnd );
        return( (MRESULT)TRUE );
    case WM_BUTTON1DBLCLK:
        apply_to( p );
        return( (MRESULT)TRUE );
    case WM_BEGINDRAG:
        /* The cell the drag began on (mp1), not the one the pointer is over
         * by now; from the keyboard (mp2 FALSE), the selected one. */
        begin_drag( p, SHORT1FROMMP( mp2 ) ? item_at( p, (SHORT)SHORT1FROMMP( mp1 ), (SHORT)SHORT2FROMMP( mp1 ) ) : (LONG)p->sel );
        return( (MRESULT)TRUE );
    case WM_CHAR: {
        USHORT fs = SHORT1FROMMP( mp1 ), vk = SHORT2FROMMP( mp2 );
        LONG   at = (LONG)p->sel;
        if( ( fs & KC_KEYUP ) || !( fs & KC_VIRTUALKEY ) ) break;
        if( vk == VK_LEFT ) at--;
        else if( vk == VK_RIGHT ) at++;
        else if( vk == VK_UP ) at -= COLS;
        else if( vk == VK_DOWN ) at += COLS;
        else if( vk == VK_HOME ) at = 0;
        else if( vk == VK_END ) at = (LONG)p->n - 1;
        else if( vk == VK_ENTER || vk == VK_NEWLINE || vk == VK_SPACE ) { apply_to( p ); return( (MRESULT)TRUE ); }
        else if( vk == VK_F1 ) { show_help( p ); return( (MRESULT)TRUE ); }
        else break;
        select_item( p, at );
        return( (MRESULT)TRUE );
    }
    case WM_HELP:
        show_help( p );
        return( 0 );
    case WM_COMMAND:
        switch( SHORT1FROMMP( mp1 ) ) {
        case ID_APPLY:  apply_to( p ); break;
        case ID_CHANGE: change_colour( p ); break;
        case ID_ADD:    add_wallpaper( p ); break;
        }
        return( 0 );
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) >= ID_MODE && SHORT1FROMMP( mp1 ) < ID_MODE + 4 && SHORT2FROMMP( mp1 ) == BN_CLICKED )
            p->mode = SHORT1FROMMP( mp1 ) - ID_MODE;
        return( 0 );
    case WM_CLOSE:
        WinDestroyWindow( p->frame );
        return( 0 );
    case WM_DESTROY:
        free_posted( p );
        memset( p, 0, sizeof( *p ) );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

HWND palette_open( HAB hab, BOOL wallpaper )
{
    Palette *p = &pals[wallpaper ? 1 : 0];
    ULONG    fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_DLGBORDER | FCF_TASKLIST, rows;
    LONG     cx, cy;
    static BOOL registered;
    if( p->frame ) {
        WinSetWindowPos( p->frame, HWND_TOP, 0, 0, 0, 0, SWP_ZORDER | SWP_ACTIVATE | SWP_SHOW | SWP_RESTORE );
        return( p->frame );
    }
    if( !registered ) {
        WinRegisterClass( hab, PAL_CLASS, pal_proc, CS_SIZEREDRAW, 0 );
        registered = TRUE;
    }
    memset( p, 0, sizeof( *p ) );
    p->wallpaper = wallpaper;
    p->mode = WRP_BG_FILL;
    if( wallpaper ) read_pictures( p ); else read_colours( p );
    rows = ( p->n + COLS - 1 ) / COLS;
    cx = 2 * MARGIN + COLS * CELL_CX;
    cy = 2 * MARGIN + (LONG)rows * CELL_CY + BAR_CY;
    p->frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, PAL_CLASS, wallpaper ? T( WALLPAPER_PALETTE ) : T( COLOR_PALETTE ),
                                   0, NULLHANDLE, 0, &p->client );
    if( !p->frame ) return( NULLHANDLE );
    {
        RECTL r;
        r.xLeft = 0; r.yBottom = 0; r.xRight = cx; r.yTop = cy;
        WinCalcFrameRect( p->frame, &r, FALSE );
        /* At the screen's top left, the Task Bar's height below its top,
         * the Wallpaper Palette a little lower than the Color Palette. */
        WinSetWindowPos( p->frame, HWND_TOP, 20, WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) - ( r.yTop - r.yBottom ) - 36 - ( wallpaper ? 40 : 0 ),
                         r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_MOVE | SWP_SIZE );
    }
    {
        /* The controls on the dialog's face, as in a dialog. */
        LONG face = SYSCLR_DIALOGBACKGROUND;
        WinSetPresParam( p->client, PP_BACKGROUNDCOLORINDEX, sizeof( face ), &face );
    }
    make_controls( p );
    place_thumbs( p );
    select_item( p, wallpaper || p->n < 2 ? 0 : 1 );
    WinShowWindow( p->frame, TRUE );
    WinSetFocus( HWND_DESKTOP, p->client );
    return( p->frame );
}
