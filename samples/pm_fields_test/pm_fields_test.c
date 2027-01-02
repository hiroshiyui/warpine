/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_fields_test.c - what the controls that hold text and lists tell and
 * take (ADR-0249): list boxes that scroll sideways (LS_HORZSCROLL,
 * LM_SETITEMWIDTH, LN_SCROLL, LS_NOADJUSTPOS), overtyping in entry fields
 * and MLEs (EM_SETINSERTMODE, EN_INSERTMODETOGGLE), the characters an entry
 * field takes (ES_SBCS, ES_DBCS), MLN_MARGIN, MLN_SEARCHPAUSE and what
 * MLM_QUERYUNDO names, the sizes of a scroll bar's SBCDATA, and the styles
 * of spin buttons.
 *
 * The program sends the controls their messages itself and needs no script.
 * Each check is written to stdout as "pm_fields_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by "pm_fields_test: done
 * <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ID_LIST   1
#define ID_ENTRY  2
#define ID_MLE    3
#define ID_SPIN   4
#define ID_COMBO  5
#define ID_BAR    6
#define MAX_CODE  0x41
#define SEARCHED  200000L        /* characters: three pauses, or so */

static HAB  hab;
static HWND frame, client;
static int  n_checks, n_passed;
/* How often each notification came, by control and code. */
static int  told[8][MAX_CODE];
/* The last MLN_MARGIN, and what it and MLN_SEARCHPAUSE are answered. */
static MLEMARGSTRUCT margin;
static LONG  paused_at;
static BOOL  take_margin, stop_search;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_fields_test: %s: ok\n", name );
    } else {
        printf( "pm_fields_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CONTROL ) {
        USHORT id = SHORT1FROMMP( mp1 ), code = SHORT2FROMMP( mp1 );
        if( id < 8 && code < MAX_CODE ) told[id][code]++;
        if( id == ID_MLE && code == MLN_MARGIN ) {
            margin = *(MLEMARGSTRUCT *)PVOIDFROMMP( mp2 );
            return MRFROMLONG( take_margin );
        }
        if( id == ID_MLE && code == MLN_SEARCHPAUSE ) {
            paused_at = LONGFROMMP( mp2 );
            return MRFROMLONG( stop_search );
        }
        return 0;
    }
    if( msg == WM_PAINT ) {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* What waits in the queue is done; the notifications are counted from 0. */
static void pump( void )
{
    QMSG qmsg;
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

static void forget( void ) { pump(); memset( told, 0, sizeof( told ) ); }

static HWND make( const char *class_name, ULONG style, USHORT id, LONG cx, LONG cy, PVOID data )
{
    return WinCreateWindow( client, (PCSZ)class_name, (PCSZ)"", WS_VISIBLE | style, 10, 10, cx, cy, client, HWND_TOP, id, data, NULL );
}

static LONG ask( HWND hwnd, ULONG msg, LONG a, LONG b )
{
    return LONGFROMMR( WinSendMsg( hwnd, msg, MPFROMLONG( a ), MPFROMLONG( b ) ) );
}

static void type( HWND hwnd, const char *s )
{
    for( ; *s; s++ ) WinSendMsg( hwnd, WM_CHAR, MPFROM2SHORT( KC_CHAR, 1 ), MPFROM2SHORT( (UCHAR)*s, 0 ) );
}

static void press( HWND hwnd, USHORT vk )
{
    WinSendMsg( hwnd, WM_CHAR, MPFROM2SHORT( KC_VIRTUALKEY, 1 ), MPFROM2SHORT( 0, vk ) );
    WinSendMsg( hwnd, WM_CHAR, MPFROM2SHORT( KC_VIRTUALKEY | KC_KEYUP, 1 ), MPFROM2SHORT( 0, vk ) );
}

static LONG text_is( HWND hwnd, const char *want )
{
    char text[64];
    WinQueryWindowText( hwnd, sizeof( text ), (PCH)text );
    if( strcmp( text, want ) != 0 ) printf( "pm_fields_test: (the text is \"%s\")\n", text );
    return( strcmp( text, want ) == 0 );
}

/* The scroll bar of `list` at its bottom. */
static HWND bar_of( HWND list )
{
    HENUM henum = WinBeginEnumWindows( list );
    HWND  bar = WinGetNextWindow( henum );
    WinEndEnumWindows( henum );
    return bar;
}

static void lists( void )
{
    HWND  list = make( WC_LISTBOX, LS_HORZSCROLL, ID_LIST, 120, 80, NULL ), bar = bar_of( list );
    LONG  range;
    HWND  plain = make( WC_LISTBOX, LS_NOADJUSTPOS, ID_BAR, 120, 75, NULL );
    SWP   swp;

    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "short" ) );
    equal( "LS_HORZSCROLL: a scroll bar", bar != NULLHANDLE, TRUE );
    equal( "nothing to scroll yet", ask( bar, SBM_QUERYRANGE, 0, 0 ), 0 );
    equal( "LM_SETITEMWIDTH", ask( list, LM_SETITEMWIDTH, 400, 0 ), TRUE );
    range = ask( bar, SBM_QUERYRANGE, 0, 0 );
    equal( "the items are wider than the list", (LONG)( (ULONG)range >> 16 ) > 200, TRUE );
    forget();
    WinSendMsg( list, WM_HSCROLL, MPFROMSHORT( FID_HORZSCROLL ), MPFROM2SHORT( 0, SB_LINERIGHT ) );
    pump();
    equal( "LN_SCROLL when they move", told[ID_LIST][LN_SCROLL], 1 );
    equal( "and the scroll bar with them", ask( bar, SBM_QUERYPOS, 0, 0 ) > 0, TRUE );
    equal( "LM_SETITEMWIDTH of less", ask( list, LM_SETITEMWIDTH, 10, 0 ), TRUE );
    equal( "goes back to the beginning", ask( bar, SBM_QUERYPOS, 0, 0 ), 0 );
    WinQueryWindowPos( plain, &swp );
    equal( "LS_NOADJUSTPOS: the height asked for", swp.cy, 75 );
    WinDestroyWindow( list );
    WinDestroyWindow( plain );
}

static void combos( void )
{
    HWND combo = make( WC_COMBOBOX, CBS_SIMPLE, ID_COMBO, 120, 80, NULL ), list = WinWindowFromID( combo, CBID_LIST );
    int  i;

    for( i = 0; i < 40; i++ ) WinSendMsg( combo, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "item" ) );
    forget();
    WinSendMsg( list, LM_SETTOPINDEX, MPFROMSHORT( 5 ), 0 );
    WinSendMsg( list, WM_CHAR, MPFROM2SHORT( KC_VIRTUALKEY, 1 ), MPFROM2SHORT( 0, VK_END ) );
    pump();
    equal( "CBN_LBSCROLL when its list scrolls", told[ID_COMBO][CBN_LBSCROLL] > 0, TRUE );
    WinDestroyWindow( combo );
}

static void entries( void )
{
    HWND entry = make( WC_ENTRYFIELD, ES_MARGIN, ID_ENTRY, 150, 20, NULL );
    HWND wide = make( WC_ENTRYFIELD, ES_MARGIN | ES_DBCS, ID_ENTRY, 150, 20, NULL );
    HWND narrow = make( WC_ENTRYFIELD, ES_MARGIN | ES_SBCS, ID_ENTRY, 150, 20, NULL );

    WinSetWindowText( entry, (PCSZ)"abcd" );
    WinSendMsg( entry, EM_SETSEL, MPFROM2SHORT( 1, 1 ), 0 );
    equal( "typing goes in between", ( type( entry, "-" ), text_is( entry, "a-bcd" ) ), TRUE );
    equal( "EM_SETINSERTMODE: it was insert mode", ask( entry, EM_SETINSERTMODE, FALSE, 0 ), TRUE );
    equal( "typing replaces", ( type( entry, "XY" ), text_is( entry, "a-XYd" ) ), TRUE );
    equal( "the system's mode", WinQuerySysValue( HWND_DESKTOP, SV_INSERTMODE ), FALSE );
    forget();
    press( entry, VK_INSERT );
    pump();
    equal( "EN_INSERTMODETOGGLE by the Insert key", told[ID_ENTRY][EN_INSERTMODETOGGLE], 1 );
    equal( "the mode is the other one", WinQuerySysValue( HWND_DESKTOP, SV_INSERTMODE ), TRUE );
    equal( "typing goes in between again", ( type( entry, "Z" ), text_is( entry, "a-XYZd" ) ), TRUE );
    equal( "ES_DBCS takes no single-byte character", ( type( wide, "a" ), text_is( wide, "" ) ), TRUE );
    equal( "ES_SBCS does", ( type( narrow, "a" ), text_is( narrow, "a" ) ), TRUE );
    WinDestroyWindow( entry );
    WinDestroyWindow( wide );
    WinDestroyWindow( narrow );
}

static void margins( HWND mle )
{
    WinSetWindowText( mle, (PCSZ)"one\r\ntwo" );
    WinSendMsg( mle, MLM_SETSEL, 0, 0 );
    forget();
    take_margin = TRUE;
    WinSendMsg( mle, WM_BUTTON1DOWN, MPFROM2SHORT( 1, 40 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    equal( "MLN_MARGIN for a press in the margin", told[ID_MLE][MLN_MARGIN], 1 );
    equal( "the left one", margin.afMargins, MLFMARGIN_LEFT );
    equal( "with its message", margin.usMouMsg, WM_BUTTON1DOWN );
    equal( "and the nearest point, a line's first", margin.iptNear == 0 || margin.iptNear == 4, TRUE );
    take_margin = FALSE;
    WinSendMsg( mle, WM_BUTTON1DOWN, MPFROM2SHORT( 1, 1 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    equal( "left to the MLE, it is a press in the text", ask( mle, MLM_QUERYSEL, MLFQS_CURSORSEL, 0 ), 4 );
    WinSendMsg( mle, WM_MOUSEMOVE, MPFROM2SHORT( 2, 2 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    equal( "of its drag nothing is told", told[ID_MLE][MLN_MARGIN], 2 );
    WinSendMsg( mle, WM_BUTTON1UP, MPFROM2SHORT( 2, 2 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    WinSendMsg( mle, WM_MOUSEMOVE, MPFROM2SHORT( 2, 2 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    equal( "after it again", told[ID_MLE][MLN_MARGIN], 3 );
    WinSendMsg( mle, WM_MOUSEMOVE, MPFROM2SHORT( 60, 40 ), MPFROM2SHORT( HT_NORMAL, 0 ) );
    equal( "in the text never", told[ID_MLE][MLN_MARGIN], 3 );
}

static void searches( HWND mle )
{
    MLE_SEARCHDATA find;
    char          *text = malloc( SEARCHED + 8 );

    memset( text, 'x', SEARCHED );
    strcpy( text + SEARCHED, "needle" );
    WinSetWindowText( mle, (PCSZ)text );
    free( text );
    memset( &find, 0, sizeof( find ) );
    find.cb = sizeof( find );
    find.pchFind = (PCHAR)"needle";
    find.cchFind = -1;
    find.iptStop = -1;
    forget();
    equal( "MLM_SEARCH of a long text", LONGFROMMR( WinSendMsg( mle, MLM_SEARCH, 0, MPFROMP( &find ) ) ), TRUE );
    equal( "finds it", find.iptStart, SEARCHED );
    equal( "MLN_SEARCHPAUSE meanwhile", told[ID_MLE][MLN_SEARCHPAUSE] > 1, TRUE );
    equal( "further on each time", paused_at > 0 && paused_at < SEARCHED, TRUE );
    stop_search = TRUE;
    find.iptStart = 0;
    equal( "TRUE stops it", LONGFROMMR( WinSendMsg( mle, MLM_SEARCH, 0, MPFROMP( &find ) ) ), FALSE );
    equal( "where it was, less what a match may begin with", paused_at - find.iptStart, (LONG)strlen( find.pchFind ) - 1 );
    stop_search = FALSE;
}

static void undoes( HWND mle )
{
    WinSetWindowText( mle, (PCSZ)"abc" );
    WinSendMsg( mle, MLM_RESETUNDO, 0, 0 );
    equal( "MLM_QUERYUNDO: nothing", ask( mle, MLM_QUERYUNDO, 0, 0 ), 0 );
    type( mle, "x" );
    equal( "names the typing", ask( mle, MLM_QUERYUNDO, 0, 0 ), MAKELONG( WM_CHAR, TRUE ) );
    WinSendMsg( mle, MLM_UNDO, 0, 0 );
    equal( "then to be redone", ask( mle, MLM_QUERYUNDO, 0, 0 ), MAKELONG( WM_CHAR, FALSE ) );
    WinSendMsg( mle, MLM_SETSEL, 0, MPFROMLONG( 1 ) );
    WinSendMsg( mle, MLM_CUT, 0, 0 );
    equal( "a cut", ask( mle, MLM_QUERYUNDO, 0, 0 ), MAKELONG( MLM_CUT, TRUE ) );
    WinSendMsg( mle, MLM_PASTE, 0, 0 );
    equal( "a paste", ask( mle, MLM_QUERYUNDO, 0, 0 ), MAKELONG( MLM_PASTE, TRUE ) );
    WinSendMsg( mle, MLM_SETTEXTCOLOR, MPFROMLONG( 0xFF0000 ), MPFROMLONG( MLE_RGB ) );
    equal( "a colour", ask( mle, MLM_QUERYUNDO, 0, 0 ), MAKELONG( MLM_SETTEXTCOLOR, TRUE ) );
    WinSendMsg( mle, MLM_UNDO, 0, 0 );
    equal( "which goes back", ask( mle, MLM_QUERYTEXTCOLOR, MLE_RGB, 0 ) != 0xFF0000, TRUE );
    equal( "the text stays", text_is( mle, "abc" ), TRUE );
    WinSendMsg( mle, MLM_SETSEL, 0, 0 );
    WinSetSysValue( HWND_DESKTOP, SV_INSERTMODE, FALSE );
    equal( "an MLE replaces, too, in overtype mode", ( type( mle, "XY" ), text_is( mle, "XYc" ) ), TRUE );
    WinSetSysValue( HWND_DESKTOP, SV_INSERTMODE, TRUE );
}

static void bars_and_spins( void )
{
    SBCDATA sbc;
    WNDPARAMS wp;
    HWND    bar, sized, spin = make( WC_SPINBUTTON, SPBS_MASTER | SPBS_NOBORDER | SPBS_FASTSPIN, ID_SPIN, 80, 24, NULL );
    LONG    value = 0;

    memset( &sbc, 0, sizeof( sbc ) );
    sbc.cb = sizeof( sbc );
    sbc.posLast = 10;
    sbc.cVisible = 5;
    sbc.cTotal = 20;
    bar = make( WC_SCROLLBAR, SBS_VERT, ID_BAR, 16, 200, &sbc );
    sized = make( WC_SCROLLBAR, SBS_VERT | SBS_THUMBSIZE, ID_BAR, 16, 200, &sbc );
    memset( &wp, 0, sizeof( wp ) );
    wp.fsStatus = WPM_CTLDATA;
    wp.cbCtlData = sizeof( sbc );
    wp.pCtlData = &sbc;
    memset( &sbc, 0, sizeof( sbc ) );
    WinSendMsg( sized, WM_QUERYWINDOWPARAMS, MPFROMP( &wp ), 0 );
    equal( "SBS_THUMBSIZE: the sizes of its data", sbc.cVisible == 5 && sbc.cTotal == 20, TRUE );
    memset( &sbc, 0, sizeof( sbc ) );
    WinSendMsg( bar, WM_QUERYWINDOWPARAMS, MPFROMP( &wp ), 0 );
    equal( "without it they are not there", sbc.cTotal, 0 );
    WinSendMsg( spin, SPBM_SETLIMITS, MPFROMLONG( 100 ), 0 );
    WinSendMsg( spin, SPBM_SETCURRENTVALUE, MPFROMLONG( 41 ), 0 );
    WinSendMsg( spin, SPBM_SPINUP, MPFROMLONG( 1 ), 0 );
    WinSendMsg( spin, SPBM_QUERYVALUE, MPFROMP( &value ), MPFROM2SHORT( 0, SPBQ_ALWAYSUPDATE ) );
    equal( "a spin button without a border spins", value, 42 );
    WinDestroyWindow( bar );
    WinDestroyWindow( sized );
    WinDestroyWindow( spin );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    HMQ   hmq;
    HWND  mle;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"Fields", WndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PCSZ)"Fields", (PCSZ)"Fields", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 60, 60, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER );
    lists();
    combos();
    entries();
    mle = make( WC_MLE, MLS_BORDER, ID_MLE, 200, 80, NULL );
    margins( mle );
    searches( mle );
    undoes( mle );
    WinDestroyWindow( mle );
    bars_and_spins();
    printf( "pm_fields_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
