/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_focus_test.c - what the windows are told when the focus or the active
 * window changes (ADR-0249, decision 3).
 *
 *   - WinFocusChange, WinSetFocus, WinSetActiveWindow, SWP_ACTIVATE, a new
 *     and a destroyed frame, a click and a dialog: the same messages in the
 *     order of WinFocusChange's page, sent before the call returns.
 *   - The FC_ flags, a message each left out.
 *   - A frame gives the focus back to the window that had it.
 *   - A window that moves the focus while it is told of its activation:
 *     the window the focus was to go to is told neither way.
 *
 * The messages are written down as letters, window first: A, B the clients,
 * a, b a child window in each; then c / C for WM_FOCUSCHANGE lost / got,
 * f / F for WM_SETFOCUS, s / S for WM_SETSELECTION, w / W for WM_ACTIVATE.
 *
 * Each check is written to stdout:
 *
 *   pm_focus_test: <name>: ok
 *   pm_focus_test: <name>: FAIL got <what was told> want <what is right>
 *
 * followed by "pm_focus_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define TOLD_LENGTH  256
#define TIMER_ID     1
#define CLICK_LIMIT  10000          /* ms to wait for the script's click */
#define ID_ENTRY     20
#define MSG_NEXT     (WM_USER + 1)

static HAB  hab;
static HWND frames[2], clients[2], childs[2];
static char told[TOLD_LENGTH];
static int  n_checks, n_passed;
static BOOL right_frames = TRUE;     /* each WM_ACTIVATE named its own frame */
static BOOL steal;                   /* B's client moves the focus on */

static void check( const char *name, const char *want )
{
    n_checks++;
    if( strcmp( told, want ) == 0 ) {
        n_passed++;
        printf( "pm_focus_test: %s: ok\n", name );
    } else {
        printf( "pm_focus_test: %s: FAIL got %s want %s\n", name, told, want );
    }
    fflush( stdout );
    told[0] = '\0';
}

static void check_that( const char *name, BOOL ok )
{
    strcpy( told, ok ? "yes" : "no" );
    check( name, "yes" );
}

static void note( HWND hwnd, char what )
{
    size_t n = strlen( told );
    char   who = hwnd == clients[0] ? 'A' : hwnd == clients[1] ? 'B' : hwnd == childs[0] ? 'a' : hwnd == childs[1] ? 'b' : '?';
    if( n + 4 > sizeof told ) return;
    if( n != 0 ) told[n++] = ' ';
    told[n++] = who;
    told[n++] = what;
    told[n] = '\0';
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_FOCUSCHANGE:
        note( hwnd, SHORT1FROMMP( mp2 ) ? 'C' : 'c' );
        /* Not handed on: a child's would go to its client as well. */
        return 0;
    case WM_SETFOCUS:
        note( hwnd, SHORT1FROMMP( mp2 ) ? 'F' : 'f' );
        return 0;
    case WM_SETSELECTION:
        note( hwnd, SHORT1FROMMP( mp1 ) ? 'S' : 's' );
        return 0;
    case WM_ACTIVATE:
        note( hwnd, SHORT1FROMMP( mp1 ) ? 'W' : 'w' );
        if( HWNDFROMMP( mp2 ) != WinQueryWindow( hwnd, QW_PARENT ) ) right_frames = FALSE;
        if( steal && SHORT1FROMMP( mp1 ) ) {
            steal = FALSE;
            WinSetFocus( HWND_DESKTOP, childs[1] );
        }
        return 0;
    case WM_ERASEBACKGROUND:
        return MRFROMSHORT( TRUE );
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static HWND make( int i, LONG x )
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    frames[i] = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PCSZ)"FocusTest", (PCSZ)"Focus", 0, NULLHANDLE, 1 + i, &clients[i] );
    childs[i] = WinCreateWindow( clients[i], (PCSZ)"FocusTest", (PCSZ)"", WS_VISIBLE, 10, 10, 60, 40, clients[i], HWND_TOP, 10, NULL, NULL );
    WinSetWindowPos( frames[i], NULLHANDLE, x, 100, 250, 200, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );
    return frames[i];
}

static BOOL topmost( HWND frame )
{
    HENUM henum = WinBeginEnumWindows( HWND_DESKTOP );
    HWND  top = WinGetNextWindow( henum );
    WinEndEnumWindows( henum );
    return top == frame;
}

/* The messages waiting are read: nothing of a change is left among them. */
static void drain( void )
{
    QMSG qmsg;
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

/* A frame made active by each call: B from A with the focus in the client. */
static void ways( void )
{
    static const char all[] = "Ac BC Af As Aw BW BS BF";

    WinSetFocus( HWND_DESKTOP, clients[0] );
    drain();
    told[0] = '\0';
    WinFocusChange( HWND_DESKTOP, clients[1], 0 );
    check( "WinFocusChange", all );
    check_that( "its frame is active and on top", WinQueryActiveWindow( HWND_DESKTOP ) == frames[1] && topmost( frames[1] ) );
    check_that( "WinQueryFocus", WinQueryFocus( HWND_DESKTOP ) == clients[1] );

    WinSetFocus( HWND_DESKTOP, clients[0] );
    check( "WinSetFocus", "Bc AC Bf Bs Bw AW AS AF" );

    WinSetActiveWindow( HWND_DESKTOP, frames[1] );
    check( "WinSetActiveWindow", all );
    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    told[0] = '\0';

    WinSetWindowPos( frames[1], HWND_TOP, 0, 0, 0, 0, SWP_ACTIVATE | SWP_ZORDER );
    check( "WinSetWindowPos with SWP_ACTIVATE", all );
    WinSetFocus( HWND_DESKTOP, clients[1] );
    check( "the focus where it is", "" );
    drain();
    check( "nothing posted as well", "" );
}

static void inside( void )
{
    WinSetFocus( HWND_DESKTOP, clients[0] );
    told[0] = '\0';
    WinSetFocus( HWND_DESKTOP, childs[0] );
    check( "to a window of the same frame", "Ac aC Af As aS aF" );
    WinSetActiveWindow( HWND_DESKTOP, frames[1] );
    check( "to the other frame", "ac BC af as Aw BW BS BF" );
    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    check( "back to the window that had it", "Bc aC Bf Bs Bw AW aS aF" );
    WinSetFocus( HWND_DESKTOP, clients[0] );
    told[0] = '\0';
}

static void flags( void )
{
    static const struct { ULONG flag; const char *name, *want; } cases[] = {
        { FC_NOSETFOCUS,      "FC_NOSETFOCUS",      "Ac BC Af As Aw BW BS" },
        { FC_NOLOSEFOCUS,     "FC_NOLOSEFOCUS",     "Ac BC As Aw BW BS BF" },
        { FC_NOSETACTIVE,     "FC_NOSETACTIVE",     "Ac BC Af As Aw BS BF" },
        { FC_NOLOSEACTIVE,    "FC_NOLOSEACTIVE",    "Ac BC Af As BW BS BF" },
        { FC_NOSETSELECTION,  "FC_NOSETSELECTION",  "Ac BC Af As Aw BW BF" },
        { FC_NOLOSESELECTION, "FC_NOLOSESELECTION", "Ac BC Af Aw BW BS BF" },
    };
    size_t i;

    for( i = 0; i < sizeof cases / sizeof cases[0]; i++ ) {
        WinSetFocus( HWND_DESKTOP, clients[0] );
        told[0] = '\0';
        WinFocusChange( HWND_DESKTOP, clients[1], cases[i].flag );
        check( cases[i].name, cases[i].want );
    }
    WinSetFocus( HWND_DESKTOP, clients[0] );
    WinFocusChange( HWND_DESKTOP, clients[1], FC_NOBRINGTOTOP );
    check_that( "FC_NOBRINGTOTOP leaves the frame below", WinQueryActiveWindow( HWND_DESKTOP ) == frames[1] && topmost( frames[0] ) );
}

static void moved_on( void )
{
    WinSetFocus( HWND_DESKTOP, clients[0] );
    told[0] = '\0';
    steal = TRUE;
    WinSetFocus( HWND_DESKTOP, clients[1] );
    check( "WinSetFocus in WM_ACTIVATE", "Ac BC Af As Aw BW bC bS bF" );
    check_that( "and there it stays", WinQueryFocus( HWND_DESKTOP ) == childs[1] );
    WinSetFocus( HWND_DESKTOP, clients[1] );
    told[0] = '\0';
}

static void gone( void )
{
    WinDestroyWindow( frames[1] );
    check( "the active frame destroyed", "Bc AC Bf Bs Bw AW AS AF" );
    make( 1, 320 );
    /* A new frame that is shown to be active, told then. */
    check( "a new frame", "Ac BC Af As Aw BW BS BF" );
    told[0] = '\0';
}

/* WinCreateDlg is 32-bit programs' only so far. */
#ifndef __x86_64__
#define HAS_DIALOG
#endif

#ifdef HAS_DIALOG
/* A dialog template as the PM Reference has DLGTEMPLATE and DLGTITEM: the
   frame and one control. The C SDK does not define them yet. */
#pragma pack( push, 1 )
struct item {
    USHORT status, cChildren, class_length, offClassName, text_length, offText;
    ULONG  flStyle;
    SHORT  x, y, cx, cy;
    USHORT id, offPresParams, offCtlData;
};
struct template {
    USHORT cbTemplate, type, codepage, offadlgti, fsTemplateStatus, iItemFocus, coffPresParams;
    struct item adlgti[2];
};
#pragma pack( pop )

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG ) {
        WinSetWindowText( WinWindowFromID( hwnd, ID_ENTRY ), (PCSZ)"text" );
        check( "nothing is told before WM_INITDLG", "" );
        WinPostMsg( hwnd, MSG_NEXT, 0, 0 );
        return 0;
    }
    if( msg == MSG_NEXT ) {
        WinDismissDlg( hwnd, 1 );
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static void dialog( void )
{
    struct template t;
    HWND dlg;

    memset( &t, 0, sizeof t );
    t.cbTemplate = sizeof t;
    t.offadlgti = (USHORT)( (char *)&t.adlgti[0] - (char *)&t );
    t.fsTemplateStatus = 1;
    t.iItemFocus = 0xFFFF;
    t.coffPresParams = 0xFFFF;
    t.adlgti[0].cChildren = 1;
    t.adlgti[0].offClassName = (USHORT)SHORT1FROMMP( (MPARAM)WC_FRAME );
    t.adlgti[0].flStyle = FS_DLGBORDER | WS_VISIBLE;
    t.adlgti[0].x = 20;
    t.adlgti[0].y = 20;
    t.adlgti[0].cx = 100;
    t.adlgti[0].cy = 60;
    t.adlgti[0].id = 100;
    t.adlgti[0].offPresParams = 0xFFFF;
    t.adlgti[0].offCtlData = 0xFFFF;
    t.adlgti[1] = t.adlgti[0];
    t.adlgti[1].cChildren = 0;
    t.adlgti[1].offClassName = (USHORT)SHORT1FROMMP( (MPARAM)WC_ENTRYFIELD );
    t.adlgti[1].flStyle = WS_VISIBLE | WS_TABSTOP;
    t.adlgti[1].x = 5;
    t.adlgti[1].y = 5;
    t.adlgti[1].cx = 50;
    t.adlgti[1].cy = 10;
    t.adlgti[1].id = ID_ENTRY;
    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    WinSetFocus( HWND_DESKTOP, clients[0] );
    drain();
    told[0] = '\0';
    dlg = WinCreateDlg( HWND_DESKTOP, frames[0], DlgProc, (PDLGTEMPLATE)&t, NULL );
    /* Its selection stays with the owner of the dialog. */
    check( "a dialog comes up", "Ac Af Aw" );
    WinProcessDlg( dlg );
    check( "a dialog goes", "AC AW AF" );
    WinDestroyWindow( dlg );
}
#endif

/* The script clicks frame B's client: told before the click is read. */
static void click( void )
{
    QMSG qmsg;
    BOOL clicked = FALSE;

    WinSetActiveWindow( HWND_DESKTOP, frames[0] );
    WinSetFocus( HWND_DESKTOP, clients[0] );
    drain();
    told[0] = '\0';
    WinStartTimer( hab, clients[0], TIMER_ID, CLICK_LIMIT );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) {
        if( qmsg.msg == WM_BUTTON1DOWN && qmsg.hwnd == clients[1] ) { clicked = TRUE; break; }
        if( qmsg.msg == WM_TIMER ) break;
        WinDispatchMsg( hab, &qmsg );
    }
    WinStopTimer( hab, clients[0], TIMER_ID );
    check( "a click on the other frame", "Ac BC Af As Aw BW BS BF" );
    check_that( "told before WinGetMsg gives the click", clicked );
}

int main( void )
{
    HMQ hmq;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"FocusTest", WndProc, 0, 0 );
    make( 0, 40 );
    make( 1, 320 );
    ways();
    inside();
    flags();
    moved_on();
    gone();
    click();
    check_that( "WM_ACTIVATE names the frame itself", right_frames );
#ifdef HAS_DIALOG
    dialog();
#endif
    printf( "pm_focus_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frames[1] );
    WinDestroyWindow( frames[0] );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
