/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_sysbitmap_test.c - the pictures of the system and what belongs to
 * them (ADR-0249, round 7b):
 *
 *   - WinGetSysBitmap: a new bitmap at each call, every one of them drawn
 *     in the window;
 *   - WinWindowFromDC: the window behind a device context;
 *   - WinCreatePointer stretches, WinQueryPointerInfo gives the pointer's
 *     own bitmaps, WinDrawPointer draws the system's pointers;
 *   - WinLockVisRegions: another thread that would hide a window waits,
 *     and still answers what is sent to it;
 *   - WinDestroyAtomTable of no table, WinQueryAtomLength of a number.
 *
 * Each check is written to stdout as "pm_sysbitmap_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_sysbitmap_test: done <passed>/<total>". The window stays until the
 * script ends it.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define CELL      48
#define COLUMNS   10
#define WM_ASKED  ( WM_USER + 1 )
#define STACK     65536

static HAB  hab;
static HWND frame, client;
static int  n_checks, n_passed;

static const ULONG pictures[] = {
    SBMP_SYSMENU, SBMP_SYSMENUDEP, SBMP_MINBUTTON, SBMP_MINBUTTONDEP, SBMP_MAXBUTTON, SBMP_MAXBUTTONDEP,
    SBMP_RESTOREBUTTON, SBMP_RESTOREBUTTONDEP, SBMP_CHILDSYSMENU, SBMP_CHILDSYSMENUDEP,
    SBMP_SBUPARROW, SBMP_SBUPARROWDEP, SBMP_SBUPARROWDIS, SBMP_SBDNARROW, SBMP_SBDNARROWDEP, SBMP_SBDNARROWDIS,
    SBMP_SBLFARROW, SBMP_SBLFARROWDEP, SBMP_SBLFARROWDIS, SBMP_SBRGARROW, SBMP_SBRGARROWDEP, SBMP_SBRGARROWDIS,
    SBMP_COMBODOWN, SBMP_MENUCHECK, SBMP_MENUATTACHED, SBMP_TREEPLUS, SBMP_TREEMINUS, SBMP_SIZEBOX,
    SBMP_DRIVE, SBMP_FILE, SBMP_FOLDER, SBMP_PROGRAM, SBMP_CHECKBOXES
};
#define N_PICTURES ( (int)( sizeof( pictures ) / sizeof( pictures[0] ) ) )

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_sysbitmap_test: %s: ok\n", name );
    } else {
        printf( "pm_sysbitmap_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

/* The error of the last call. */
static LONG error( void )
{
    return( (LONG)ERRORIDERROR( WinGetLastError( hab ) ) );
}

static void size_of( HBITMAP hbm, LONG *cx, LONG *cy, LONG *bits )
{
    BITMAPINFOHEADER2 head;

    memset( &head, 0, sizeof( head ) );
    head.cbFix = sizeof( head );
    GpiQueryBitmapInfoHeader( hbm, &head );
    *cx = (LONG)head.cx;
    *cy = (LONG)head.cy;
    *bits = (LONG)head.cBitCount;
}

static MRESULT EXPENTRY wnd_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        HPS    hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        RECTL  rcl;
        int    i;

        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, CLR_WHITE );
        for( i = 0; i < N_PICTURES; i++ ) {
            HBITMAP hbm = WinGetSysBitmap( HWND_DESKTOP, pictures[i] );
            POINTL  at;

            at.x = 8 + CELL * ( i % COLUMNS );
            at.y = rcl.yTop - CELL * ( i / COLUMNS + 1 );
            WinDrawBitmap( hps, hbm, NULL, &at, CLR_DARKBLUE, CLR_WHITE, DBM_NORMAL );
            GpiDeleteBitmap( hbm );
        }
        WinDrawPointer( hps, 8, 8, WinQuerySysPointer( HWND_DESKTOP, SPTR_ARROW, FALSE ), DP_NORMAL );
        WinDrawPointer( hps, 56, 8, WinQuerySysPointer( HWND_DESKTOP, SPTR_FOLDER, TRUE ), DP_NORMAL );
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_CLOSE:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static void bitmaps( void )
{
    HBITMAP a = WinGetSysBitmap( HWND_DESKTOP, SBMP_SBUPARROW ), b = WinGetSysBitmap( HWND_DESKTOP, SBMP_SBUPARROW );
    LONG    cx, cy, bits;
    int     i, there = 0;

    equal( "a new bitmap at each call", a != NULLHANDLE && b != NULLHANDLE && a != b, 1 );
    size_of( a, &cx, &cy, &bits );
    equal( "an arrow is as wide as a scroll bar", cx, WinQuerySysValue( HWND_DESKTOP, SV_CXVSCROLL ) );
    equal( "it is the program's to delete", GpiDeleteBitmap( a ), TRUE );
    GpiDeleteBitmap( b );
    for( i = 0; i < N_PICTURES; i++ ) {
        a = WinGetSysBitmap( HWND_DESKTOP, pictures[i] );
        there += a != NULLHANDLE;
        GpiDeleteBitmap( a );
    }
    equal( "every picture is there", there, N_PICTURES );
    a = WinGetSysBitmap( HWND_DESKTOP, SBMP_MENUCHECK );
    size_of( a, &cx, &cy, &bits );
    equal( "the check mark has two colours", bits, 1 );
    GpiDeleteBitmap( a );
}

static void contexts( void )
{
    DEVOPENSTRUC dop;
    HDC          window = WinOpenWindowDC( client ), memory;

    equal( "the window of a device context", WinWindowFromDC( window ) == client, 1 );
    memset( &dop, 0, sizeof( dop ) );
    dop.pszDriverName = (PSZ)"DISPLAY";
    memory = DevOpenDC( hab, OD_MEMORY, (PSZ)"*", 5L, (PDEVOPENDATA)&dop, NULLHANDLE );
    WinGetLastError( hab );
    equal( "a memory's has none", WinWindowFromDC( memory ) == NULLHANDLE, 1 );
    equal( "and that is an error", error(), 0x207C /* PMERR_INV_HDC */ );
    DevCloseDC( memory );
}

/* A bitmap of `cx` x `cy` pels, all of them `color`. */
static HBITMAP plain( LONG cx, LONG cy, LONG color, USHORT bits )
{
    BITMAPINFOHEADER2 head;
    DEVOPENSTRUC      dop;
    SIZEL             size = { 0, 0 };
    POINTL            to;
    HBITMAP           hbm;
    HDC               hdc;
    HPS               hps;

    memset( &dop, 0, sizeof( dop ) );
    dop.pszDriverName = (PSZ)"DISPLAY";
    hdc = DevOpenDC( hab, OD_MEMORY, (PSZ)"*", 5L, (PDEVOPENDATA)&dop, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &size, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    memset( &head, 0, sizeof( head ) );
    head.cbFix = sizeof( head );
    head.cx = (ULONG)cx;
    head.cy = (ULONG)cy;
    head.cPlanes = 1;
    head.cBitCount = bits;
    hbm = GpiCreateBitmap( hps, &head, 0L, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiSetColor( hps, color );
    to.x = to.y = 0;
    GpiMove( hps, &to );
    to.x = cx - 1;
    to.y = cy - 1;
    GpiBox( hps, DRO_FILL, &to, 0L, 0L );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( hbm );
}

static void pointers( void )
{
    LONG        side = WinQuerySysValue( HWND_DESKTOP, SV_CXICON ), cx, cy, bits;
    HBITMAP     masks = plain( 16, 32, CLR_BLACK, 1 ), red = plain( 16, 16, CLR_RED, 24 );
    POINTERINFO info, back;
    HPOINTER    hptr;
    HBITMAP     first;

    memset( &info, 0, sizeof( info ) );
    info.fPointer = FALSE;
    info.xHotspot = 4;
    info.yHotspot = 8;
    info.hbmPointer = masks;
    info.hbmColor = red;
    hptr = WinCreatePointerIndirect( HWND_DESKTOP, &info );
    GpiDeleteBitmap( masks );
    GpiDeleteBitmap( red );
    memset( &back, 0xFF, sizeof( back ) );
    equal( "an icon's information", WinQueryPointerInfo( hptr, &back ), TRUE );
    equal( "it is an icon", (LONG)back.fPointer, FALSE );
    equal( "its hot spot in the icon's pels", back.xHotspot, 4 * side / 16 );
    equal( "and from the bottom", back.yHotspot, 8 * side / 16 );
    size_of( back.hbmPointer, &cx, &cy, &bits );
    equal( "the masks are two of the icon's size", cx * 1000 + cy, side * 1000 + 2 * side );
    size_of( back.hbmColor, &cx, &cy, &bits );
    equal( "the colours one", cx * 1000 + cy, side * 1000 + side );
    equal( "no mini icon", back.hbmMiniPointer == NULLHANDLE, 1 );
    first = back.hbmPointer;
    WinQueryPointerInfo( hptr, &back );
    equal( "the same bitmaps again", back.hbmPointer == first, 1 );
    WinDestroyPointer( hptr );
    equal( "they go with the pointer", GpiDeleteBitmap( first ) == TRUE, 0 );
    equal( "the system's arrow is a pointer",
           WinQueryPointerInfo( WinQuerySysPointer( HWND_DESKTOP, SPTR_ARROW, FALSE ), &back ) && back.fPointer, 1 );
    equal( "with masks", back.hbmPointer != NULLHANDLE, 1 );
}

static void atoms( void )
{
    HATOMTBL table = WinQuerySystemAtomTable();

    WinGetLastError( hab );
    equal( "no atom table to destroy", (LONG)WinDestroyAtomTable( NULLHANDLE ), 0 );
    equal( "is no error", error(), 0 );
    equal( "a number's length", (LONG)WinQueryAtomLength( table, 7 ), 6 );
}

/* The other thread: its own window, hidden while the first holds the
 * visible regions. */
static HWND          other;
static HEV           ready, go;
static volatile LONG hidden, asked;

static MRESULT EXPENTRY other_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_ASKED ) {
        asked = hidden ? 2 : 1;
        return( MRFROMLONG( 7 ) );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static void APIENTRY other_thread( ULONG arg )
{
    HAB  my_hab = WinInitialize( 0 );
    HMQ  my_hmq = WinCreateMsgQueue( my_hab, 0 );
    QMSG qmsg;

    (void)arg;
    WinRegisterClass( my_hab, (PCSZ)"SysBmpOther", other_proc, 0L, 0 );
    other = WinCreateWindow( HWND_DESKTOP, (PCSZ)"SysBmpOther", (PCSZ)"", WS_VISIBLE, 600, 20, 40, 40, NULLHANDLE, HWND_TOP, 9, NULL, NULL );
    DosPostEventSem( ready );
    DosWaitEventSem( go, SEM_INDEFINITE_WAIT );
    WinShowWindow( other, FALSE );
    hidden = 1;
    DosPostEventSem( ready );
    while( WinGetMsg( my_hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( my_hab, &qmsg );
    WinDestroyWindow( other );
    WinDestroyMsgQueue( my_hmq );
    WinTerminate( my_hab );
}

static void visible_regions( void )
{
    TID   tid;
    ULONG count;

    equal( "nothing to unlock", WinLockVisRegions( HWND_DESKTOP, FALSE ), FALSE );
    DosCreateEventSem( NULL, &ready, 0, FALSE );
    DosCreateEventSem( NULL, &go, 0, FALSE );
    if( DosCreateThread( &tid, (PFNTHREAD)other_thread, 0, 0, STACK ) != 0 ) {
        equal( "a second thread", 0, 1 );
        return;
    }
    DosWaitEventSem( ready, SEM_INDEFINITE_WAIT );
    DosResetEventSem( ready, &count );
    equal( "the visible regions locked", WinLockVisRegions( HWND_DESKTOP, TRUE ), TRUE );
    equal( "twice", WinLockVisRegions( HWND_DESKTOP, TRUE ), TRUE );
    DosPostEventSem( go );
    DosSleep( 200 );
    equal( "another thread's window stays", WinIsWindowVisible( other ), TRUE );
    equal( "while that thread waits", hidden, 0 );
    equal( "and answers", (LONG)LONGFROMMR( WinSendMsg( other, WM_ASKED, 0, 0 ) ), 7 );
    equal( "before it goes on", asked, 1 );
    WinLockVisRegions( HWND_DESKTOP, FALSE );
    DosSleep( 100 );
    equal( "one lock is left", hidden, 0 );
    equal( "the second unlock", WinLockVisRegions( HWND_DESKTOP, FALSE ), TRUE );
    DosWaitEventSem( ready, SEM_INDEFINITE_WAIT );
    equal( "then it is hidden", WinIsWindowVisible( other ), FALSE );
    WinPostMsg( other, WM_QUIT, 0, 0 );
    DosWaitThread( &tid, DCWW_WAIT );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    HMQ   hmq;
    QMSG  qmsg;
    HPS   hps;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"SysBmpClient", wnd_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0L, &flags, (PCSZ)"SysBmpClient", (PCSZ)"System bitmaps", 0L, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 60, 200, 500, 330, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    WinUpdateWindow( client );

    bitmaps();
    contexts();
    pointers();
    atoms();
    visible_regions();
    hps = WinGetPS( HWND_DESKTOP );
    equal( "a presentation space of the desktop", hps != NULLHANDLE, 1 );
    equal( "released", WinReleasePS( hps ), TRUE );

    printf( "pm_sysbitmap_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}
