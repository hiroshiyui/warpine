/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_subclass_test.c - painting, subclassing, frame formatting, dialog
 * items of the application's own class, and a thread's windows
 *
 * A standard frame at desktop (100, 200), 400 x 300, with a client. The
 * program checks, on its own:
 *
 *   WinUpdateWindow paints at once, and a WinBeginPaint presentation space
 *   is clipped to the update rectangle (only the invalidated square turns
 *   blue);
 *   a child window's presentation space (WinGetPS) draws at the child's
 *   place in the client;
 *   WinShowWindow invalidates a window it shows;
 *   WinSubclassWindow on an entry field returns the built-in procedure
 *   (also reported by WinQueryClassInfo), which the subclass passes
 *   messages on to: a WM_CHAR typed through the subclass reaches the field;
 *   a subclassed control is repainted through its subclass when its parent
 *   paints (a static label the subclass paints pink, the field's subclass
 *   passing WM_PAINT on), once (round eight P3);
 *   a subclassed frame answers WM_QUERYFRAMECTLCOUNT and WM_FORMATFRAME
 *   when it is sized, and the tool bar it places above the client stays
 *   there;
 *   built-in controls answer WM_QUERYDLGCODE and WM_MATCHMNEMONIC;
 *   a click in an auto radio group changes a subclassed button's state
 *   through its subclass, as BM_SETCHECK (round nine follow-ups);
 *   WinSetWindowText, WinQueryWindowText, WinQueryWindowTextLength and
 *   WinSetDlgItemText go through a window's procedure as
 *   WM_SETWINDOWPARAMS / WM_QUERYWINDOWPARAMS: the entry field's subclass
 *   sees them and passes them on, a label's subclass answers them itself
 *   (its own text, a refused change), a built-in control answers them
 *   with its text, and a window of the program's class keeps none
 *   (WinDefWindowProc: FALSE, sizes of 0; ADR-0209);
 *   the same changes made by messages posted to a modal dialog's controls,
 *   which the loop of WinDlgBox dispatches, go through the subclasses too
 *   (round fifty-one);
 *   the windows of a thread that ends without destroying them go with it.
 *
 * Then a dialog holds an entry field, a "Dial" control (this program's own
 * class) and an OK button. The integration test types
 *
 *   Alt+Z   no built-in control has Z: WinDefDlgProc asks the Dial
 *           (WM_MATCHMNEMONIC), which says TRUE and takes the focus;
 *   Tab     the Dial's WinDefWindowProc passes the key to its owner, the
 *           dialog, which moves on to OK;
 *   Shift+Tab  back to the Dial;
 *   Alt+O   OK's mnemonic, through the Dial and the dialog: OK is pressed,
 *           through its subclass as BM_CLICK (round nine P3).
 *
 * Each check is written to stdout:
 *
 *   pm_subclass_test: <name>: ok
 *   pm_subclass_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_subclass_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDSPIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_subclass_test.h"

#define TOOL_H 24

static HAB   hab;
static HWND  frame, client, kid, field, toolbar, label;
static PFNWP old_label;
static int   n_field_paint = 0, n_label_paint = 0;
static int   n_checks = 0;
static int   n_passed = 0;
static LONG  paint_color = CLR_YELLOW;
static int   n_client_paint = 0, n_kid_paint = 0;
static PFNWP old_field, old_frame;
static int   n_field_char = 0, n_count = 0, n_format = 0, n_hittest = 0;
static int   n_trackframe = 0, n_querytrack = 0;
static SWP   before_loop;
/* The smallest the frame lets itself be sized to (WM_QUERYTRACKINFO). */
#define MIN_TRACK_CX 300
#define MIN_TRACK_CY 250
static int   n_match = 0, n_dial_focus = 0;
/* OK's subclass: the BM_CLICKs it passed on (round nine P3). */
static PFNWP old_ok;
/* A spin button's and a combination box's subclassed fields (round
   thirteen P2): what WM_SETWINDOWPARAMS gave them; the combination box's
   refuses while refuse_combo is set. */
static PFNWP old_sfield, old_cfield;
static int   n_sfield_set = 0, n_cfield_set = 0, refuse_combo = 0;
static char  sfield_got[16], cfield_got[16];
#ifndef CBID_EDIT
#define CBID_EDIT 0x029B
#endif
static int   n_ok_click = 0;
static USHORT last_match = 0;
/* A radio button's subclass: the BM_SETCHECKs a click sent through it
 * (round nine follow-ups). */
static PFNWP old_radio;
static int   n_radio_setcheck = 0;
static LONG  last_radio_check = -1;
static HWND  thread_frame = NULLHANDLE;
/* Another thread setting and reading the field's text (round thirteen
   P2): its calls' results, and whether the subclass saw them as sends
   across threads. */
static volatile int far_done = 0;
static BOOL  far_set = FALSE;
static LONG  far_len = 0;
static char  far_text[16];
static int   n_field_across = 0;
static int   n_field_set = 0, n_field_query = 0;
static int   n_own_set = 0;
static char  own_got[16];
static ULONG own_got_cch = 0;
static PFNWP old_own;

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
    char *p = append_str( append_str( line, "pm_subclass_test: " ), what );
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

/* The colour index of client pel (x, y). */
static LONG client_pel( LONG x, LONG y )
{
    POINTL pt;
    HPS    hps = WinGetPS( client );
    LONG   c;
    pt.x = x; pt.y = y;
    c = GpiQueryPel( hps, &pt );
    WinReleasePS( hps );
    return c;
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, paint_color );
        WinEndPaint( hps );
        n_client_paint++;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY KidProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_GREEN );
        WinEndPaint( hps );
        n_kid_paint++;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* The entry field's subclass: counts characters, passes everything on. */
static MRESULT EXPENTRY FieldProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CHAR ) n_field_char++;
    if( msg == WM_PAINT ) n_field_paint++;
    if( msg == WM_SETWINDOWPARAMS ) n_field_set++;
    if( ( msg == WM_SETWINDOWPARAMS || msg == WM_QUERYWINDOWPARAMS ) && WinInSendMsg( hab ) ) n_field_across++;
    if( msg == WM_QUERYWINDOWPARAMS ) n_field_query++;
    return old_field( hwnd, msg, mp1, mp2 );
}

/* Copy WM_SETWINDOWPARAMS's text (at most n - 1 bytes) into got. */
static void params_text( MPARAM mp1, char *got, int n )
{
    PWNDPARAMS wp = (PWNDPARAMS)mp1;
    int        len = 0;
    if( wp != NULL && ( wp->fsStatus & WPM_TEXT ) && wp->pszText != NULL ) {
        len = (int)wp->cchText < n - 1 ? (int)wp->cchText : n - 1;
        memcpy( got, wp->pszText, len );
    }
    got[len] = '\0';
}

static int n_sfield_lost;

static MRESULT EXPENTRY SpinFieldProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_SETFOCUS && !SHORT1FROMMP( mp2 ) ) n_sfield_lost++;
    if( msg == WM_SETWINDOWPARAMS ) {
        n_sfield_set++;
        params_text( mp1, sfield_got, sizeof( sfield_got ) );
    }
    return old_sfield( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY ComboFieldProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_SETWINDOWPARAMS ) {
        n_cfield_set++;
        params_text( mp1, cfield_got, sizeof( cfield_got ) );
        if( refuse_combo ) return (MRESULT)FALSE;
    }
    return old_cfield( hwnd, msg, mp1, mp2 );
}

/* A label whose subclass keeps its own text: it answers "secret" and
 * refuses every change, keeping what it was given. */
static MRESULT EXPENTRY OwnTextProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    PWNDPARAMS wp = (PWNDPARAMS)mp1;
    if( msg == WM_QUERYWINDOWPARAMS ) {
        if( wp->fsStatus & WPM_CCHTEXT ) wp->cchText = 6;
        if( ( wp->fsStatus & WPM_TEXT ) && wp->cchText > 0 ) {
            ULONG n = wp->cchText - 1 < 6 ? wp->cchText - 1 : 6;
            memcpy( wp->pszText, "secret", n );
            wp->pszText[n] = 0;
            wp->cchText = n;
        }
        return (MRESULT)TRUE;
    }
    if( msg == WM_SETWINDOWPARAMS ) {
        ULONG n = wp->cchText < sizeof( own_got ) - 1 ? wp->cchText : sizeof( own_got ) - 1;
        n_own_set++;
        own_got_cch = wp->cchText;
        if( wp->fsStatus & WPM_TEXT ) memcpy( own_got, wp->pszText, n );
        own_got[n] = 0;
        return (MRESULT)FALSE;
    }
    return old_own( hwnd, msg, mp1, mp2 );
}

/* The label's subclass: paints the label itself, pink. */
static MRESULT EXPENTRY LabelProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_PAINT ) {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_PINK );
        WinEndPaint( hps );
        n_label_paint++;
        return 0;
    }
    return old_label( hwnd, msg, mp1, mp2 );
}

/* The frame's subclass: one more frame control, a tool bar above the client. */
static MRESULT EXPENTRY FrameProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    /* Presses on the frame's title bar are refused (ADR-0058 addendum):
     * the test's drag of it leaves the frame where it is. The rest of the
     * chrome (its sizing border) is let through. */
    if( msg == WM_HITTEST ) {
        HWND  title = WinWindowFromID( hwnd, FID_TITLEBAR );
        SWP   t;
        SHORT x = SHORT1FROMMP( mp1 ), y = SHORT2FROMMP( mp1 );
        n_hittest++;
        if( title && WinQueryWindowPos( title, &t ) && x >= t.x && x < t.x + t.cx && y >= t.y && y < t.y + t.cy )
            return (MRESULT)HT_DISCARD;
        return (MRESULT)HT_NORMAL;
    }
    /* Its sizing with the pointer is its own (ADR-0089 phase 2): it is
     * asked for the limits, and keeps itself at least 300 x 250. */
    if( msg == WM_TRACKFRAME ) n_trackframe++;
    if( msg == WM_QUERYTRACKINFO ) {
        PTRACKINFO ti = (PTRACKINFO)mp2;
        MRESULT    r = old_frame( hwnd, msg, mp1, mp2 );
        n_querytrack++;
        ti->ptlMinTrackSize.x = MIN_TRACK_CX;
        ti->ptlMinTrackSize.y = MIN_TRACK_CY;
        return r;
    }
    if( msg == WM_QUERYFRAMECTLCOUNT ) {
        n_count++;
        return (MRESULT)( (ULONG)old_frame( hwnd, msg, mp1, mp2 ) + 1 );
    }
    if( msg == WM_FORMATFRAME ) {
        PSWP  swp = (PSWP)mp1;
        ULONG n = (ULONG)old_frame( hwnd, msg, mp1, mp2 );
        ULONG i;
        n_format++;
        for( i = 0; i < n; i++ ) {
            if( swp[i].hwnd == client ) {
                swp[i].cy -= TOOL_H;
                swp[n].fl = SWP_SIZE | SWP_MOVE | SWP_SHOW;
                swp[n].x = swp[i].x;
                swp[n].y = swp[i].y + swp[i].cy;
                swp[n].cx = swp[i].cx;
                swp[n].cy = TOOL_H;
                swp[n].hwnd = toolbar;
                swp[n].hwndInsertBehind = HWND_TOP;
                return (MRESULT)( n + 1 );
            }
        }
        return (MRESULT)n;
    }
    return old_frame( hwnd, msg, mp1, mp2 );
}

/* The dialog's own control: Z is its mnemonic. */
static MRESULT EXPENTRY DialProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_MATCHMNEMONIC: {
        USHORT c = SHORT1FROMMP( mp1 );
        n_match++;
        last_match = c;
        return (MRESULT)( c == 'z' || c == 'Z' );
    }
    case WM_SETFOCUS:
        if( SHORT1FROMMP( mp2 ) ) n_dial_focus++;
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_CYAN );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* Radio button B's subclass: Warpine changes its state through here when
 * a click in its group checks or clears it (round nine follow-ups). */
static MRESULT EXPENTRY RadioProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == BM_SETCHECK ) {
        n_radio_setcheck++;
        last_radio_check = SHORT1FROMMP( mp1 );
    }
    return old_radio( hwnd, msg, mp1, mp2 );
}

/* OK's subclass: a dialog's key presses it through here (round nine P3). */
static MRESULT EXPENTRY OkProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == BM_CLICK ) n_ok_click++;
    return old_ok( hwnd, msg, mp1, mp2 );
}

/* A modal dialog's controls changed by posted messages: WinDlgBox's own
 * loop gives them to the built-in controls, no call of the program's. */
static HWND loop_ra, loop_rb, loop_sfield, loop_cfield;


static MRESULT EXPENTRY LoopProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG ) {
        HWND spin = WinCreateWindow( hwnd, WC_SPINBUTTON, "", SPBS_MASTER | SPBS_NUMERICONLY | WS_VISIBLE,
                                     120, 60, 80, 22, hwnd, HWND_TOP, 40, NULL, NULL );
        HWND combo = WinCreateWindow( hwnd, WC_COMBOBOX, "", CBS_DROPDOWN | WS_VISIBLE,
                                      10, 40, 100, 90, hwnd, HWND_TOP, 41, NULL, NULL );
        loop_ra = WinCreateWindow( hwnd, WC_BUTTON, "A", BS_AUTORADIOBUTTON | WS_VISIBLE, 120, 5, 40, 20, hwnd, HWND_TOP, 21, NULL, NULL );
        loop_rb = WinCreateWindow( hwnd, WC_BUTTON, "B", BS_AUTORADIOBUTTON | WS_VISIBLE, 120, 30, 40, 20, hwnd, HWND_TOP, 22, NULL, NULL );
        WinSendMsg( loop_rb, BM_SETCHECK, MPFROMSHORT( 1 ), 0 );
        WinSendMsg( spin, SPBM_SETLIMITS, MPFROMLONG( 20 ), MPFROMLONG( 0 ) );
        WinSendMsg( spin, SPBM_SETCURRENTVALUE, MPFROMLONG( 5 ), 0 );
        WinSendMsg( combo, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Apple" ) );
        WinSendMsg( combo, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Pear" ) );
        loop_sfield = WinQueryWindow( spin, QW_TOP );
        loop_cfield = WinWindowFromID( combo, CBID_EDIT );
        old_radio = WinSubclassWindow( loop_rb, RadioProc );
        old_sfield = WinSubclassWindow( loop_sfield, SpinFieldProc );
        old_cfield = WinSubclassWindow( loop_cfield, ComboFieldProc );
        n_radio_setcheck = n_sfield_set = n_cfield_set = 0;
        WinPostMsg( loop_ra, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        WinPostMsg( spin, SPBM_SPINUP, MPFROMLONG( 1 ), 0 );
        WinPostMsg( spin, SPBM_SPINUP, MPFROMLONG( 1 ), 0 );
        WinPostMsg( combo, LM_SELECTITEM, MPFROMSHORT( 1 ), MPFROMSHORT( TRUE ) );
        WinSetFocus( HWND_DESKTOP, loop_sfield );
        n_sfield_lost = 0;
        WinPostMsg( loop_ra, WM_BUTTON1DOWN, MPFROM2SHORT( 5, 5 ), 0 );
        WinPostMsg( hwnd, WM_USER, 0, 0 );
        WinPostMsg( loop_ra, WM_BUTTON1UP, MPFROM2SHORT( 5, 5 ), 0 );
        return (MRESULT)TRUE;
    }
    if( msg == WM_USER ) {
        char buf[16];
        int  lost = n_sfield_lost;   /* before any PM call */
        check( "in a modal dialog's loop: a click takes the focus, and the loser is told at once", lost, 1 );
        check( "in a modal dialog's loop: a click on radio A clears B through its subclass",
               n_radio_setcheck == 1 && last_radio_check == 0, TRUE );
        check( "... and it is cleared", (LONG)WinSendMsg( loop_rb, BM_QUERYCHECK, 0, 0 ), 0 );
        check( "... A checked", (LONG)WinSendMsg( loop_ra, BM_QUERYCHECK, 0, 0 ), 1 );
        check( "... each value spun to reaches the subclassed field", n_sfield_set == 2 && strcmp( sfield_got, "7" ) == 0, TRUE );
        WinQueryWindowText( loop_sfield, sizeof( buf ), buf );
        check( "... which the field carried out", strcmp( buf, "7" ), 0 );
        check( "... a combination box's selection its own", n_cfield_set == 1 && strcmp( cfield_got, "Pear" ) == 0, TRUE );
        WinQueryWindowText( loop_cfield, sizeof( buf ), buf );
        check( "... carried out too", strcmp( buf, "Pear" ), 0 );
        WinDismissDlg( hwnd, 77 );
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static void dialog_checks( HWND dlg )
{
    check( "the Dial was asked one mnemonic", n_match, 1 );
    check( "... Z", last_match == 'z' || last_match == 'Z', TRUE );
    check( "the Dial took the focus twice (Alt+Z, Shift+Tab)", n_dial_focus, 2 );
    check( "OK was pressed through the Dial's owner", TRUE, TRUE );
    check( "... through OK's subclass, as BM_CLICK", n_ok_click, 1 );
    (void)dlg;
}

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == DID_OK ) {
        dialog_checks( hwnd );
        WinDestroyWindow( hwnd );
        WinPostMsg( client, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static void APIENTRY ThreadFn( ULONG arg )
{
    HAB   h = WinInitialize( 0 );
    HMQ   q = WinCreateMsgQueue( h, 0 );
    ULONG fl = FCF_TITLEBAR;
    HWND  c;
    (void)arg;
    (void)q;
    thread_frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "SubTest", "Thread", 0, NULLHANDLE, 0, &c );
    /* Ends without WinDestroyWindow or WinDestroyMsgQueue. */
}

static void APIENTRY FarTextFn( ULONG arg )
{
    HAB h = WinInitialize( 0 );
    HMQ q = WinCreateMsgQueue( h, 0 );
    (void)arg;
    far_set = WinSetWindowText( field, "Far" );
    far_len = WinQueryWindowText( field, sizeof( far_text ), far_text );
    WinDestroyMsgQueue( q );
    WinTerminate( h );
    far_done = 1;
}

static void run_checks( void )
{
    RECTL     r, rc0, rc1;
    CLASSINFO ci;
    SWP       swp;
    TID       tid;
    char      text[16];
    HWND      dlg, name, ok;
    int       before;

    /* WinUpdateWindow paints at once; the WinBeginPaint PS is clipped. */
    paint_color = CLR_YELLOW;
    WinInvalidateRect( client, NULL, FALSE );
    before = n_client_paint;
    WinUpdateWindow( client );
    check( "WinUpdateWindow paints before it returns", n_client_paint - before, 1 );
    check( "the client is yellow", client_pel( 300, 100 ), CLR_YELLOW );
    paint_color = CLR_BLUE;
    r.xLeft = 200; r.yBottom = 150; r.xRight = 220; r.yTop = 170;
    WinInvalidateRect( client, &r, FALSE );
    WinUpdateWindow( client );
    check( "the update rectangle is painted", client_pel( 210, 160 ), CLR_BLUE );
    check( "the rest is clipped away", client_pel( 300, 100 ), CLR_YELLOW );

    /* A child window's PS draws at its place. */
    {
        HPS   hps = WinGetPS( kid );
        RECTL kr;
        WinQueryWindowRect( kid, &kr );
        WinFillRect( hps, &kr, CLR_RED );
        WinReleasePS( hps );
    }
    check( "the child's PS drew at the child", client_pel( 25, 35 ), CLR_RED );
    check( "... not at the client's origin", client_pel( 5, 5 ), CLR_YELLOW );

    /* WinShowWindow invalidates what it shows. */
    WinShowWindow( kid, FALSE );
    before = n_kid_paint;
    WinShowWindow( kid, TRUE );
    WinUpdateWindow( kid );
    check( "a shown window is painted", n_kid_paint - before, 1 );

    /* Subclassing a built-in control. */
    old_field = WinSubclassWindow( field, FieldProc );
    check( "WinSubclassWindow gives the built-in procedure", old_field != NULL, TRUE );
    check( "WinQueryClassInfo(WC_ENTRYFIELD)", WinQueryClassInfo( hab, WC_ENTRYFIELD, &ci ), TRUE );
    check( "... reports the same procedure", ci.pfnWindowProc == old_field, TRUE );
    WinSetFocus( HWND_DESKTOP, field );
    WinSendMsg( field, WM_CHAR, MPFROMSH2CH( KC_CHAR, 1, 0 ), MPFROM2SHORT( 'A', 0 ) );
    check( "the subclass saw WM_CHAR", n_field_char, 1 );
    WinQueryWindowText( field, sizeof( text ), text );
    check( "... and passed it on to the field", strcmp( text, "A" ), 0 );

    /* Subclassed controls are repainted through their subclass. */
    {
        QMSG q;
        old_label = WinSubclassWindow( label, LabelProc );
        n_field_paint = n_label_paint = 0;
        paint_color = CLR_YELLOW;
        WinInvalidateRect( client, NULL, FALSE );
        WinUpdateWindow( client );
        WinUpdateWindow( label );
        WinUpdateWindow( field );
        check( "the client's paint repaints a subclassed label through its subclass", n_label_paint, 1 );
        check( "... which painted it pink", client_pel( 310, 40 ), CLR_PINK );
        check( "the field's subclass got WM_PAINT", n_field_paint, 1 );
        check( "... and passed it on: the field is drawn", client_pel( 155, 35 ) != CLR_YELLOW, TRUE );
        check( "no WM_PAINT left for the label",
               WinPeekMsg( hab, &q, label, WM_PAINT, WM_PAINT, PM_NOREMOVE ), FALSE );
        check( "... nor for the field",
               WinPeekMsg( hab, &q, field, WM_PAINT, WM_PAINT, PM_NOREMOVE ), FALSE );
    }

    /* Built-in controls answer the dialog's questions. */
    check( "WM_QUERYDLGCODE of an entry field",
           (LONG)WinSendMsg( field, WM_QUERYDLGCODE, 0, 0 ) & DLGC_ENTRYFIELD, DLGC_ENTRYFIELD );

    /* A subclassed frame formats its controls. */
    WinQueryWindowRect( client, &rc0 );
    old_frame = WinSubclassWindow( frame, FrameProc );
    check( "a standard frame has the built-in procedure", old_frame != NULL, TRUE );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, 400, 320, SWP_SIZE );
    check( "WM_QUERYFRAMECTLCOUNT was asked", n_count >= 1, TRUE );
    check( "WM_FORMATFRAME was asked", n_format >= 1, TRUE );
    WinQueryWindowRect( client, &rc1 );
    check( "the client gave room to the tool bar", rc1.yTop - rc0.yTop, 20 - TOOL_H );
    WinQueryWindowPos( toolbar, &swp );
    check( "the tool bar is 24 pels high", swp.cy, TOOL_H );
    check( "... and visible", WinIsWindowVisible( toolbar ), TRUE );

    /* An auto radio group, out of sight in a box of its own, its second
     * button subclassed: a click on the first clears the second through
     * its subclass, a click on the second checks it through there too. */
    {
        HWND box = WinCreateWindow( client, WC_STATIC, "", SS_TEXT, 0, 0, 100, 60, client, HWND_TOP, 20, NULL, NULL );
        HWND ra = WinCreateWindow( box, WC_BUTTON, "A", BS_AUTORADIOBUTTON | WS_VISIBLE, 0, 0, 50, 20, box, HWND_TOP, 21, NULL, NULL );
        HWND rb = WinCreateWindow( box, WC_BUTTON, "B", BS_AUTORADIOBUTTON | WS_VISIBLE, 0, 30, 50, 20, box, HWND_TOP, 22, NULL, NULL );
        WinSendMsg( rb, BM_SETCHECK, MPFROMSHORT( 1 ), 0 );
        old_radio = WinSubclassWindow( rb, RadioProc );
        WinSendMsg( ra, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        check( "a click on radio A clears B through B's subclass", n_radio_setcheck, 1 );
        check( "... as BM_SETCHECK 0", last_radio_check, 0 );
        check( "... which B's built-in procedure carried out",
               (LONG)WinSendMsg( rb, BM_QUERYCHECK, 0, 0 ), 0 );
        check( "... A checked", (LONG)WinSendMsg( ra, BM_QUERYCHECK, 0, 0 ), 1 );
        WinSendMsg( rb, BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        check( "a click on B checks it through its subclass", n_radio_setcheck == 2 && last_radio_check == 1, TRUE );
        check( "... and clears A", (LONG)WinSendMsg( ra, BM_QUERYCHECK, 0, 0 ), 0 );
        WinDestroyWindow( box );
    }

    /* A window's text through its procedure (ADR-0209). */
    {
        HWND      own = WinCreateWindow( client, WC_STATIC, "Plain", SS_TEXT | DT_LEFT, 0, 0, 60, 20,
                                         client, HWND_TOP, 30, NULL, NULL );
        WNDPARAMS wp;
        char      buf[16];
        n_field_set = n_field_query = 0;
        check( "WinSetWindowText on the subclassed field", WinSetWindowText( field, "Hello" ), TRUE );
        check( "... was WM_SETWINDOWPARAMS through its subclass", n_field_set, 1 );
        WinQueryWindowText( field, sizeof( text ), text );
        check( "... which the field carried out", strcmp( text, "Hello" ), 0 );
        check( "WinQueryWindowText asked the subclass WM_QUERYWINDOWPARAMS", n_field_query, 1 );
        check( "WinQueryWindowTextLength through it too", WinQueryWindowTextLength( field ) == 5 && n_field_query == 2, TRUE );

        memset( &wp, 0, sizeof( wp ) );
        wp.fsStatus = WPM_CCHTEXT | WPM_CBPRESPARAMS | WPM_CBCTLDATA;
        wp.cbPresParams = wp.cbCtlData = 99;
        check( "a built-in label answers WM_QUERYWINDOWPARAMS itself",
               (LONG)WinSendMsg( own, WM_QUERYWINDOWPARAMS, MPFROMP( &wp ), 0 ), TRUE );
        check( "... its text's length, no presentation parameters or control data",
               wp.cchText == 5 && wp.cbPresParams == 0 && wp.cbCtlData == 0, TRUE );
        check( "... each flag cleared as it was answered", wp.fsStatus, 0 );

        old_own = WinSubclassWindow( own, OwnTextProc );
        check( "a subclass keeping its own text refuses WinSetWindowText", WinSetWindowText( own, "new" ), FALSE );
        check( "... after it was given the text and its length", n_own_set == 1 && strcmp( own_got, "new" ) == 0 && own_got_cch == 3, TRUE );
        check( "WinQueryWindowText gives the subclass's text", WinQueryWindowText( own, sizeof( buf ), buf ), 6 );
        check( "... \"secret\"", strcmp( buf, "secret" ), 0 );
        check( "... cut to a short buffer", WinQueryWindowText( own, 4, buf ) == 3 && strcmp( buf, "sec" ) == 0, TRUE );
        check( "WinQueryWindowTextLength its length", WinQueryWindowTextLength( own ), 6 );
        check( "WinSetDlgItemText on it goes through the subclass too",
               WinSetDlgItemText( client, 30, "item" ) == FALSE && n_own_set == 2 && strcmp( own_got, "item" ) == 0, TRUE );
        check( "a window of the program's class keeps no text: WinDefWindowProc says FALSE",
               WinSetWindowText( kid, "kid" ), FALSE );
        strcpy( buf, "stale" );
        check( "... WinQueryWindowText gives an empty string",
               WinQueryWindowText( kid, sizeof( buf ), buf ) == 0 && buf[0] == 0, TRUE );
        check( "... WinQueryWindowTextLength 0", WinQueryWindowTextLength( kid ), 0 );
        wp.fsStatus = WPM_CCHTEXT | WPM_CBCTLDATA;
        wp.cchText = wp.cbCtlData = 99;
        check( "... its WM_QUERYWINDOWPARAMS is FALSE", (LONG)WinSendMsg( kid, WM_QUERYWINDOWPARAMS, MPFROMP( &wp ), 0 ), FALSE );
        check( "... with the sizes set to 0", wp.cchText == 0 && wp.cbCtlData == 0, TRUE );
        WinDestroyWindow( own );
        /* The field as it was, for the test's picture. */
        WinSetWindowText( field, "A" );
    }

    /* Warpine's own changes of a spin button's and a combination box's
       field go through the field's subclass (round thirteen P2). */
    {
        HWND spin = WinCreateWindow( client, WC_SPINBUTTON, "", SPBS_MASTER | SPBS_NUMERICONLY | WS_VISIBLE,
                                     220, 200, 80, 22, client, HWND_TOP, 40, NULL, NULL );
        HWND combo = WinCreateWindow( client, WC_COMBOBOX, "", CBS_DROPDOWN | WS_VISIBLE,
                                      220, 100, 100, 90, client, HWND_TOP, 41, NULL, NULL );
        HWND sfield = WinQueryWindow( spin, QW_TOP );
        HWND cfield = WinWindowFromID( combo, CBID_EDIT );
        char buf[16];
        check( "a spin button has its field", sfield != NULLHANDLE, TRUE );
        check( "a combination box its CBID_EDIT field", cfield != NULLHANDLE, TRUE );
        old_sfield = WinSubclassWindow( sfield, SpinFieldProc );
        old_cfield = WinSubclassWindow( cfield, ComboFieldProc );
        WinSendMsg( spin, SPBM_SETLIMITS, MPFROMLONG( 20 ), MPFROMLONG( 0 ) );
        n_sfield_set = 0;
        WinSendMsg( spin, SPBM_SETCURRENTVALUE, MPFROMLONG( 12 ), 0 );
        check( "SPBM_SETCURRENTVALUE reaches the subclassed field", n_sfield_set, 1 );
        check( "... as WM_SETWINDOWPARAMS with \"12\"", strcmp( sfield_got, "12" ), 0 );
        WinQueryWindowText( sfield, sizeof( buf ), buf );
        check( "... which the field carried out", strcmp( buf, "12" ), 0 );
        WinSendMsg( spin, SPBM_SPINUP, MPFROMLONG( 1 ), 0 );
        check( "SPBM_SPINUP through it too", n_sfield_set == 2 && strcmp( sfield_got, "13" ) == 0, TRUE );

        WinSendMsg( combo, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Apple" ) );
        WinSendMsg( combo, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( "Pear" ) );
        n_cfield_set = 0;
        WinSendMsg( combo, LM_SELECTITEM, MPFROMSHORT( 1 ), MPFROMSHORT( TRUE ) );
        check( "a combination box's selection reaches its subclassed field", n_cfield_set, 1 );
        check( "... as WM_SETWINDOWPARAMS with \"Pear\"", strcmp( cfield_got, "Pear" ), 0 );
        WinQueryWindowText( cfield, sizeof( buf ), buf );
        check( "... which the field carried out", strcmp( buf, "Pear" ), 0 );
        refuse_combo = 1;
        WinSendMsg( combo, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
        WinQueryWindowText( cfield, sizeof( buf ), buf );
        check( "a subclass refusing it keeps the field's text",
               n_cfield_set == 2 && strcmp( cfield_got, "Apple" ) == 0 && strcmp( buf, "Pear" ) == 0, TRUE );
        refuse_combo = 0;
        WinDestroyWindow( spin );
        WinDestroyWindow( combo );
    }
    check( "... and the loop went on to its end",
           (LONG)WinDlgBox( HWND_DESKTOP, frame, LoopProc, NULLHANDLE, ID_LOOP, NULL ), 77 );

    /* Another thread's WinSetWindowText / WinQueryWindowText reach the
       field's subclass as sends across threads (WinInSendMsg TRUE there).
       Warpine runs the procedure on the calling thread; this thread only
       waits for the other to end (round thirteen P2). */
    {
        QMSG q;
        n_field_set = n_field_query = n_field_across = 0;
        DosCreateThread( &tid, FarTextFn, 0, 0, 65536 );
        while( !far_done ) {
            if( WinPeekMsg( hab, &q, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
            else DosSleep( 1 );
        }
        DosWaitThread( &tid, DCWW_WAIT );
        check( "another thread's WinSetWindowText on the field", far_set, TRUE );
        check( "... through its subclass, as a send across threads", n_field_set == 1 && n_field_across == 2, TRUE );
        check( "... and its WinQueryWindowText", far_len == 3 && strcmp( far_text, "Far" ) == 0 && n_field_query == 1, TRUE );
        WinSetWindowText( field, "A" );
    }

    /* A thread's windows end with it. */
    DosCreateThread( &tid, ThreadFn, 0, 0, 65536 );
    DosWaitThread( &tid, DCWW_WAIT );
    check( "the thread made a window", thread_frame != NULLHANDLE, TRUE );
    check( "... which went with the thread", WinIsWindow( hab, thread_frame ), FALSE );

    /* The dialog with a control of this program's class. */
    dlg = WinLoadDlg( HWND_DESKTOP, frame, DlgProc, NULLHANDLE, ID_DLG, NULL );
    check( "the dialog is loaded", dlg != NULLHANDLE, TRUE );
    name = WinWindowFromID( dlg, ID_NAME );
    ok = WinWindowFromID( dlg, DID_OK );
    check( "WM_MATCHMNEMONIC: ~OK matches o", (LONG)WinSendMsg( ok, WM_MATCHMNEMONIC, MPFROMSHORT( 'o' ), 0 ), TRUE );
    check( "... not z", (LONG)WinSendMsg( ok, WM_MATCHMNEMONIC, MPFROMSHORT( 'z' ), 0 ), FALSE );
    old_ok = WinSubclassWindow( ok, OkProc );
    WinSetFocus( HWND_DESKTOP, name );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "SubTest", ClientProc, CS_SIZEREDRAW, 0 );
    WinRegisterClass( hab, "Kid", KidProc, 0, 0 );
    WinRegisterClass( hab, "Dial", DialProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "SubTest",
                                "Subclassing", WS_VISIBLE, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    kid = WinCreateWindow( client, "Kid", "", WS_VISIBLE, 20, 30, 60, 40, client, HWND_TOP, 10, NULL, NULL );
    field = WinCreateWindow( client, WC_ENTRYFIELD, "", WS_VISIBLE | ES_MARGIN, 150, 30, 120, 20,
                             client, HWND_TOP, 11, NULL, NULL );
    label = WinCreateWindow( client, WC_STATIC, "Label", SS_TEXT | DT_LEFT | WS_VISIBLE, 300, 30, 60, 20,
                             client, HWND_TOP, 12, NULL, NULL );
    toolbar = WinCreateWindow( frame, WC_STATIC, "Tools", SS_TEXT | DT_LEFT | DT_VCENTER | WS_VISIBLE,
                               0, 0, 10, 10, frame, HWND_TOP, 0x7F00, NULL, NULL );
    run_checks();
    WinQueryWindowPos( frame, &before_loop );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    /* The title bar dragged by the test: asked of the subclassed frame,
     * which refused it, so the frame did not move. Then its bottom-right
     * corner dragged far in: the frame tracked it itself, held to the
     * size its WM_QUERYTRACKINFO answer gave. */
    {
        SWP pos;
        WinQueryWindowPos( frame, &pos );
        check( "a press on the frame's chrome asked it WM_HITTEST", n_hittest >= 1, TRUE );
        check( "... which refused the title bar's drag: the frame's top left stayed",
               pos.x == before_loop.x && pos.y + pos.cy == before_loop.y + before_loop.cy, TRUE );
        check( "a press on its sizing border sent it WM_TRACKFRAME", n_trackframe >= 1, TRUE );
        check( "... and WinDefWindowProc asked it WM_QUERYTRACKINFO", n_querytrack >= 1, TRUE );
        /* Then a keyboard size (Alt+F8, round six): WM_TRACKFRAME again,
         * the arrows held to the same minimum. */
        check( "a keyboard size sent it WM_TRACKFRAME too", n_trackframe >= 2, TRUE );
        check( "... and was asked WM_QUERYTRACKINFO again", n_querytrack >= 2, TRUE );
        check( "... whose minimum size held the drag", pos.cx == MIN_TRACK_CX && pos.cy == MIN_TRACK_CY, TRUE );
    }

    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_subclass_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
