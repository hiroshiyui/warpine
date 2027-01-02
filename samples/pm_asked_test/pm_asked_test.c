/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_asked_test.c - what PM's windows answer about themselves (ADR-0249):
 * WM_QUERYCTLTYPE, WM_QUERYCONVERTPOS, WM_QUERYHELPINFO, WM_SETHELPINFO;
 * and WM_NEXTMENU, by which the arrow keys go from the menu bar to the
 * system menu and back. The integration test drives the keys:
 *
 *   F10, Left         past the beginning of the bar: the system menu
 *   Right             back to the bar, its first pull-down open
 *   Enter             its first item (WM_COMMAND 101)
 *   F10, Right, Right past the end of the bar: the system menu
 *   Left              the bar's last item, its pull-down open
 *   Enter             its first item (WM_COMMAND 201)
 *
 * Each check is written to stdout as "pm_asked_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by "pm_asked_test: done
 * <passed>/<total>" when the second command came.
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define IDM_FILE 100
#define IDM_OPEN 101
#define IDM_EDIT 200
#define IDM_COPY 201
#define MAX_ASKED 8

#ifndef CCT_STATICTEXT          /* (no public number in Open Watcom's) */
#define CCT_STATICTEXT 1
#endif

static HAB   hab;
static HWND  frame, client, bar;
static PFNWP frame_proc;
static int   n_checks, n_passed;
/* What the frame was asked and what it answered. */
static struct { BOOL of_bar, previous, answered_system, answered_bar; } asked[MAX_ASKED];
static int   n_asked;
static ULONG commands[2];
static int   n_commands;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_asked_test: %s: ok\n", name );
    } else {
        printf( "pm_asked_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY FrameProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    MRESULT r = frame_proc( hwnd, msg, mp1, mp2 );

    if( msg == WM_NEXTMENU && n_asked < MAX_ASKED ) {
        asked[n_asked].of_bar = HWNDFROMMP( mp1 ) == bar;
        asked[n_asked].previous = SHORT1FROMMP( mp2 ) != 0;
        asked[n_asked].answered_system = (HWND)LONGFROMMR( r ) == WinWindowFromID( frame, FID_SYSMENU );
        asked[n_asked].answered_bar = (HWND)LONGFROMMR( r ) == bar;
        n_asked++;
    }
    return r;
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, NULL );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return 0;
    }
    case WM_COMMAND:
        if( n_commands < 2 ) commands[n_commands++] = SHORT1FROMMP( mp1 );
        if( n_commands == 2 ) WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static HWND make( const char *class_name, ULONG style, USHORT id )
{
    return WinCreateWindow( client, (PCSZ)class_name, (PCSZ)"x", WS_VISIBLE | style, 20, 20 + 40 * id, 100, 30,
                            client, HWND_TOP, id, NULL, NULL );
}

static LONG type_of( HWND hwnd ) { return LONGFROMMR( WinSendMsg( hwnd, WM_QUERYCTLTYPE, 0, 0 ) ); }

static void types( void )
{
    HWND entry = make( WC_ENTRYFIELD, ES_MARGIN, 1 ), push = make( WC_BUTTON, BS_PUSHBUTTON, 2 );
    HWND check = make( WC_BUTTON, BS_AUTOCHECKBOX, 3 ), list = make( WC_LISTBOX, 0, 4 );
    RECTL rcl, field;

    equal( "a frame is a control", type_of( frame ), CCT_FRAME );
    equal( "the program's window is none", type_of( client ), 0 );
    equal( "an entry field", type_of( entry ), CCT_ENTRYFIELD );
    equal( "a push button", type_of( push ), CCT_PUSHBUTTON );
    equal( "a check box", type_of( check ), CCT_CHECKBOX );
    equal( "a list box", type_of( list ), CCT_LISTBOX );
    equal( "a menu", type_of( bar ), CCT_MENU );

    memset( &rcl, 7, sizeof( rcl ) );
    equal( "a button converts no text", LONGFROMMR( WinSendMsg( push, WM_QUERYCONVERTPOS, MPFROMP( &rcl ), 0 ) ), QCP_NOCONVERT );
    equal( "and says no place", rcl.xLeft, 0x07070707L );
    WinSetFocus( HWND_DESKTOP, entry );
    WinUpdateWindow( entry );
    equal( "an entry field does", LONGFROMMR( WinSendMsg( entry, WM_QUERYCONVERTPOS, MPFROMP( &rcl ), 0 ) ), QCP_CONVERT );
    WinQueryWindowRect( entry, &field );
    WinMapWindowPoints( entry, HWND_DESKTOP, (PPOINTL)&field, 2 );
    equal( "at its cursor, on the screen", rcl.xLeft >= field.xLeft && rcl.xRight <= field.xRight && rcl.yBottom >= field.yBottom && rcl.yTop <= field.yTop, TRUE );
    equal( "which is as high as its text", rcl.yTop - rcl.yBottom > 8, TRUE );
    equal( "a window leaves it to PM", LONGFROMMR( WinSendMsg( client, WM_QUERYCONVERTPOS, MPFROMP( &rcl ), 0 ) ), QCP_CONVERT );
    equal( "which knows no cursor", rcl.xLeft == -1 && rcl.yBottom == -1 && rcl.xRight == 0 && rcl.yTop == 0, TRUE );
    WinDestroyWindow( entry );
    WinDestroyWindow( push );
    WinDestroyWindow( check );
    WinDestroyWindow( list );
}

static void help( void )
{
    HELPINIT init;
    HWND     instance;

    memset( &init, 0, sizeof( init ) );
    init.cb = sizeof( init );
    instance = WinCreateHelpInstance( hab, &init );
    equal( "a frame has no help instance yet", LONGFROMMR( WinSendMsg( frame, WM_QUERYHELPINFO, 0, 0 ) ), 0 );
    equal( "WM_SETHELPINFO of a window that is none", LONGFROMMR( WinSendMsg( frame, WM_SETHELPINFO, MPFROMHWND( client ), 0 ) ), FALSE );
    equal( "WM_SETHELPINFO", LONGFROMMR( WinSendMsg( frame, WM_SETHELPINFO, MPFROMHWND( instance ), 0 ) ), TRUE );
    equal( "WM_QUERYHELPINFO gives it back", (HWND)LONGFROMMR( WinSendMsg( frame, WM_QUERYHELPINFO, 0, 0 ) ) == instance, TRUE );
    equal( "and WinQueryHelpInstance", WinQueryHelpInstance( frame ) == instance, TRUE );
    WinAssociateHelpInstance( NULLHANDLE, frame );
    equal( "taken away by the call", LONGFROMMR( WinSendMsg( frame, WM_QUERYHELPINFO, 0, 0 ) ), 0 );
    WinDestroyHelpInstance( instance );
}

static void add( HWND menu, USHORT id, const char *text, HWND sub )
{
    MENUITEM mi;

    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT | ( sub != NULLHANDLE ? MIS_SUBMENU : 0 );
    mi.id = id;
    mi.hwndSubMenu = sub;
    WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( text ) );
}

static HWND submenu( USHORT id, USHORT item, const char *text )
{
    HWND menu = WinCreateWindow( HWND_OBJECT, WC_MENU, (PCSZ)"", 0, 0, 0, 0, 0, HWND_OBJECT, HWND_TOP, id, NULL, NULL );
    add( menu, item, text, NULLHANDLE );
    return menu;
}

static void named( const char *what, int i, BOOL of_bar, BOOL previous )
{
    char text[80];

    sprintf( text, "%s: the frame was asked", what );
    equal( text, i < n_asked, TRUE );
    sprintf( text, "%s: for that menu", what );
    equal( text, asked[i].of_bar, of_bar );
    sprintf( text, "%s: for that end", what );
    equal( text, asked[i].previous, previous );
    sprintf( text, "%s: it named the other menu", what );
    equal( text, of_bar ? asked[i].answered_system : asked[i].answered_bar, TRUE );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG fcf = FCF_TITLEBAR | FCF_SIZEBORDER | FCF_SYSMENU;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"AskedTest", WndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, (PCSZ)"AskedTest", (PCSZ)"Asked", 0, NULLHANDLE, 1, &client );
    bar = WinCreateWindow( frame, WC_MENU, (PCSZ)"", MS_ACTIONBAR | WS_VISIBLE, 0, 0, 0, 0, frame, HWND_TOP, FID_MENU, NULL, NULL );
    add( bar, IDM_FILE, "~File", submenu( IDM_FILE, IDM_OPEN, "~Open" ) );
    add( bar, IDM_EDIT, "~Edit", submenu( IDM_EDIT, IDM_COPY, "~Copy" ) );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );
    /* The frame itself answers, subclassed or not. */
    help();
    equal( "what a frame is, as it was made", LONGFROMMR( WinSendMsg( frame, WM_QUERYCTLTYPE, 0, 0 ) ), CCT_FRAME );
    frame_proc = WinSubclassWindow( frame, FrameProc );
    WinSetWindowPos( frame, HWND_TOP, 50, 50, 400, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );
    WinUpdateWindow( frame );

    types();
    help();
    WinSetFocus( HWND_DESKTOP, client );
    fflush( stdout );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    named( "Left in the bar", 0, TRUE, TRUE );
    named( "Right in the system menu", 1, FALSE, FALSE );
    equal( "then the bar's first item was open", commands[0], IDM_OPEN );
    named( "Right in the bar", 2, TRUE, FALSE );
    named( "Left in the system menu", 3, FALSE, TRUE );
    equal( "then the bar's last item was open", commands[1], IDM_COPY );
    equal( "and nobody asked more", n_asked, 4 );

    printf( "pm_asked_test: done %d/%d\n", n_passed, n_checks );
    fflush( stdout );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
