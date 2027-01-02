/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_class_test.c - classes and styles of windows, and what a frame looks
 * beyond itself for (ADR-0249):
 *
 *   - a class without a procedure and a dialog without one: what happened
 *     is posted (WM_PPAINT, WM_PSETFOCUS, WM_PSYSCOLORCHANGE, WM_PSIZE,
 *     WM_PACTIVATE, WM_PCONTROL);
 *   - CS_PUBLIC is the shell's; a broadcast to frames reaches windows of a
 *     class with CS_FRAME;
 *   - a frame made with WS_MAXIMIZED or WS_MINIMIZED, and WS_ANIMATE;
 *   - WM_SYSCOMMAND with SC_NEXT, SC_NEXTFRAME, SC_NEXTWINDOW, SC_HELPKEYS,
 *     SC_HELPINDEX and SC_HELPEXTENDED;
 *   - messages only programs send arrive as they were sent.
 *
 * Each check is written to stdout as "pm_class_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by "pm_class_test: done
 * <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stddef.h>
#include <string.h>

#define ID_ENTRY     10
#define ID_TO_FRAMES ( WM_USER + 1 )
#define MAX_KEPT     64

static HAB  hab;
static int  n_checks, n_passed;
static struct { HWND hwnd; ULONG msg, mp1, mp2; } kept[MAX_KEPT];
static int  n_kept;
/* What window procedure WndProc got last of what is looked for. */
static HWND  heard_by;
static ULONG heard, heard_mp1, heard_mp2;
static int   frames_told, others_told;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_class_test: %s: ok\n", name );
    } else {
        printf( "pm_class_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_SYSCOMMAND:
    case WM_SYSVALUECHANGED:
    case WM_PAINTCLIPBOARD:
    case WM_SIZECLIPBOARD:
    case WM_HSCROLLCLIPBOARD:
    case WM_VSCROLLCLIPBOARD:
    case HM_QUERY_KEYS_HELP:
        heard_by = hwnd; heard = msg;
        heard_mp1 = LONGFROMMP( mp1 ); heard_mp2 = LONGFROMMP( mp2 );
        if( msg != WM_SYSCOMMAND ) return 0;
        break;
    case ID_TO_FRAMES:
        others_told++;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY FrameLikeProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == ID_TO_FRAMES ) frames_told++;
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* Reads the queue empty, keeping what was read, dispatching all of it. */
static void empty_queue( void )
{
    QMSG qmsg;

    n_kept = 0;
    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) {
        if( n_kept < MAX_KEPT ) {
            kept[n_kept].hwnd = qmsg.hwnd;
            kept[n_kept].msg = qmsg.msg;
            kept[n_kept].mp1 = LONGFROMMP( qmsg.mp1 );
            kept[n_kept].mp2 = LONGFROMMP( qmsg.mp2 );
            n_kept++;
        }
        WinDispatchMsg( hab, &qmsg );
    }
}

/* Message msg of window hwnd among those read last, -1 when there is none. */
static int find( HWND hwnd, ULONG msg )
{
    int i;

    for( i = 0; i < n_kept; i++ ) if( kept[i].hwnd == hwnd && kept[i].msg == msg ) return i;
    return -1;
}

static LONG mp1_of( int i ) { return i < 0 ? -1 : (LONG)kept[i].mp1; }
static LONG mp2_of( int i ) { return i < 0 ? -1 : (LONG)kept[i].mp2; }

static HWND std_window( const char *class, const char *title, ULONG style, ULONG flags, HWND *client )
{
    return WinCreateStdWindow( HWND_DESKTOP, style, &flags, (PSZ)class, (PSZ)title, 0, NULLHANDLE, 1, client );
}

static void without_procedure( void )
{
    HWND      frame, client, entry;
    CLASSINFO info;
    int       i;

    equal( "a class without a procedure is registered", WinRegisterClass( hab, (PSZ)"Told", NULL, CS_SIZEREDRAW, 0 ), TRUE );
    equal( "PM has one for it", WinQueryClassInfo( hab, (PSZ)"Told", &info ) && info.pfnWindowProc != NULL, TRUE );
    frame = std_window( "Told", "Told by posts", 0, FCF_TITLEBAR | FCF_SIZEBORDER, &client );
    empty_queue();
    WinSetWindowPos( frame, HWND_TOP, 40, 40, 300, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinSetFocus( HWND_DESKTOP, client );
    empty_queue();
    i = find( client, WM_PSIZE );
    equal( "its size is posted", i >= 0 && SHORT1FROMMP( MPFROMLONG( kept[i].mp2 ) ) > 200, TRUE );
    equal( "that it became active", mp1_of( find( client, WM_PACTIVATE ) ), TRUE );
    equal( "that it has the focus", mp2_of( find( client, WM_PSETFOCUS ) ), TRUE );
    equal( "that it is to be painted", mp1_of( find( client, WM_PPAINT ) ), 0 );
    WinInvalidateRect( client, NULL, FALSE );
    empty_queue();
    equal( "each time", find( client, WM_PPAINT ) >= 0, TRUE );
    equal( "after which it is painted", WinQueryUpdateRect( client, NULL ), FALSE );
    WinSendMsg( client, WM_SYSCOLORCHANGE, MPFROMLONG( 1 ), 0 );
    empty_queue();
    equal( "changed colours", mp1_of( find( client, WM_PSYSCOLORCHANGE ) ), 1 );

    entry = WinCreateWindow( client, WC_ENTRYFIELD, (PSZ)"", WS_VISIBLE, 10, 10, 100, 20, client, HWND_TOP, ID_ENTRY, NULL, NULL );
    WinSetWindowText( entry, (PSZ)"more" );
    empty_queue();
    i = find( client, WM_PCONTROL );
    equal( "what its control says", i >= 0 && SHORT1FROMMP( MPFROMLONG( kept[i].mp1 ) ) == ID_ENTRY, TRUE );
    equal( "without the control's pointers", mp2_of( i ), 0 );
    equal( "the default procedure does the rest", LONGFROMMR( WinSendMsg( client, WM_QUERYCONVERTPOS, MPFROMP( &info ), 0 ) ), QCP_CONVERT );
    WinDestroyWindow( frame );
}

/* A dialog with one push button, as a template has it. */
static struct {
    DLGTEMPLATE t;
    DLGTITEM    button;
    CHAR        text[8];
} template;

static void dialog_without_procedure( void )
{
    DLGTITEM *dlg = template.t.adlgti;
    HWND      hwnd;

    template.t.cbTemplate = sizeof( template );
    template.t.offadlgti = offsetof( DLGTEMPLATE, adlgti );
    template.t.fsTemplateStatus = 1;
    template.t.iItemFocus = 0xFFFF;
    strcpy( template.text, "OK" );
    dlg->cChildren = 1;
    dlg->offClassName = 1;                                   /* WC_FRAME */
    dlg->offText = (USHORT)( (PCHAR)template.text - (PCHAR)&template );
    dlg->cchText = 2;
    dlg->flStyle = WS_VISIBLE | FS_DLGBORDER;
    dlg->x = dlg->y = 20; dlg->cx = 120; dlg->cy = 60;
    dlg->offPresParams = dlg->offCtlData = 0xFFFF;
    template.button = *dlg;
    template.button.cChildren = 0;
    template.button.offClassName = 3;                        /* WC_BUTTON */
    template.button.flStyle = WS_VISIBLE | WS_TABSTOP;
    template.button.x = template.button.y = 5; template.button.cx = 40; template.button.cy = 14;
    template.button.id = DID_OK;

    hwnd = WinCreateDlg( HWND_DESKTOP, NULLHANDLE, NULL, &template.t, NULL );
    equal( "a dialog without a procedure is made", hwnd != NULLHANDLE, TRUE );
    empty_queue();
    equal( "it is painted", find( hwnd, WM_PAINT ) >= 0, TRUE );
    equal( "which is posted", find( hwnd, WM_PPAINT ) >= 0, TRUE );
    WinSendMsg( hwnd, WM_CONTROL, MPFROM2SHORT( 7, 1 ), MPFROMLONG( 9 ) );
    empty_queue();
    equal( "so is what a control says", mp1_of( find( hwnd, WM_PCONTROL ) ), 7 | 1L << 16 );
    WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( DID_OK ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
    equal( "a button ends it", WinProcessDlg( hwnd ), DID_OK );
    WinDestroyWindow( hwnd );
}

static void class_styles( void )
{
    HWND frame, client;

    equal( "a public class is not a program's", WinRegisterClass( hab, (PSZ)"Public", WndProc, CS_PUBLIC, 0 ), FALSE );
    equal( "which is an error", ERRORIDERROR( WinGetLastError( hab ) ), PMERR_INVALID_FLAG );
    equal( "a class of frames is", WinRegisterClass( hab, (PSZ)"FrameLike", FrameLikeProc, CS_FRAME, 0 ), TRUE );
    frame = std_window( "Class", "Classes", 0, FCF_TITLEBAR, &client );
    WinCreateWindow( client, (PSZ)"FrameLike", NULL, 0, 0, 0, 10, 10, client, HWND_TOP, 1, NULL, NULL );
    WinCreateWindow( client, (PSZ)"Class", NULL, 0, 0, 0, 10, 10, client, HWND_TOP, 2, NULL, NULL );
    WinBroadcastMsg( client, ID_TO_FRAMES, 0, 0, BMSG_SEND | BMSG_FRAMEONLY );
    equal( "a broadcast to frames reaches its window", frames_told, 1 );
    equal( "and no other", others_told, 0 );
    WinBroadcastMsg( client, ID_TO_FRAMES, 0, 0, BMSG_SEND );
    equal( "one to all both", frames_told + others_told, 3 );
    WinDestroyWindow( frame );
}

static LONG has_place( const SWP *swp, LONG x, LONG y, LONG cx, LONG cy )
{
    return swp->x == x && swp->y == y && swp->cx == cx && swp->cy == cy;
}

static void made_in_a_state( void )
{
    HWND frame, client;
    SWP  swp;
    LONG wide = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN );

    frame = WinCreateWindow( HWND_DESKTOP, WC_FRAME, (PSZ)"Large", WS_VISIBLE | WS_MAXIMIZED | WS_ANIMATE, 50, 60, 200, 150, NULLHANDLE, HWND_TOP, 3, NULL, NULL );
    WinQueryWindowPos( frame, &swp );
    equal( "a frame made maximized is", swp.fl & ( SWP_MAXIMIZE | SWP_MINIMIZE ), SWP_MAXIMIZE );
    equal( "as wide as the screen", swp.cx >= wide, TRUE );
    equal( "has the style", (LONG)( WinQueryWindowULong( frame, QWL_STYLE ) & ( WS_MAXIMIZED | WS_MINIMIZED ) ), WS_MAXIMIZED );
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE );
    WinQueryWindowPos( frame, &swp );
    equal( "and goes back to where it was made", has_place( &swp, 50, 60, 200, 150 ), TRUE );
    WinDestroyWindow( frame );

    frame = WinCreateWindow( HWND_DESKTOP, WC_FRAME, (PSZ)"Small", WS_VISIBLE | WS_MINIMIZED, 50, 60, 200, 150, NULLHANDLE, HWND_TOP, 3, NULL, NULL );
    WinQueryWindowPos( frame, &swp );
    equal( "one made minimized is", swp.fl & ( SWP_MAXIMIZE | SWP_MINIMIZE ), SWP_MINIMIZE );
    WinSetWindowPos( frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE );
    WinQueryWindowPos( frame, &swp );
    equal( "and goes back, too", has_place( &swp, 50, 60, 200, 150 ), TRUE );
    WinDestroyWindow( frame );

    frame = std_window( "Class", "Neither", WS_VISIBLE | WS_MAXIMIZED, FCF_TITLEBAR | FCF_SHELLPOSITION, &client );
    WinQueryWindowPos( frame, &swp );
    equal( "WinCreateStdWindow ignores them", swp.fl & ( SWP_MAXIMIZE | SWP_MINIMIZE ), 0 );
    WinDestroyWindow( frame );

    template.t.adlgti[0].flStyle |= WS_MAXIMIZED;
    frame = WinCreateDlg( HWND_DESKTOP, NULLHANDLE, WinDefDlgProc, &template.t, NULL );
    WinQueryWindowPos( frame, &swp );
    equal( "a dialog's template may have them", swp.fl & ( SWP_MAXIMIZE | SWP_MINIMIZE ), SWP_MAXIMIZE );
    WinDestroyWindow( frame );
}

static HWND command( HWND frame, ULONG cmd )
{
    heard = 0;
    WinSendMsg( frame, WM_SYSCOMMAND, MPFROMSHORT( (USHORT)cmd ), MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    return WinQueryActiveWindow( HWND_DESKTOP );
}

static void system_commands( void )
{
    HELPINIT init;
    HWND     a, b, owned, client, help;

    a = std_window( "Class", "Class A", WS_VISIBLE, FCF_TITLEBAR | FCF_TASKLIST | FCF_SHELLPOSITION, &client );
    b = std_window( "Class", "Class B", WS_VISIBLE, FCF_TITLEBAR | FCF_TASKLIST | FCF_SHELLPOSITION, NULL );
    WinSetActiveWindow( HWND_DESKTOP, a );
    equal( "SC_NEXT goes to the next main window", command( a, SC_NEXT ) == b, TRUE );
    equal( "and round", command( b, SC_NEXT ) == a, TRUE );
    equal( "SC_NEXTFRAME to the next frame", command( a, SC_NEXTFRAME ) == b, TRUE );
    owned = std_window( "Class", "Class C", WS_VISIBLE, FCF_TITLEBAR | FCF_SHELLPOSITION, NULL );
    WinSetOwner( owned, a );
    WinSetActiveWindow( HWND_DESKTOP, a );
    equal( "SC_NEXTWINDOW to one with the same owner", command( a, SC_NEXTWINDOW ) == b, TRUE );
    equal( "and back", command( b, SC_NEXTWINDOW ) == a, TRUE );
    equal( "one with another owner stays", command( owned, SC_NEXTWINDOW ) == a, TRUE );

    command( a, SC_HELPKEYS );
    equal( "help a frame has none of goes to the client", heard == WM_SYSCOMMAND && heard_by == client && heard_mp1 == SC_HELPKEYS, TRUE );
    command( a, SC_HELPINDEX );
    equal( "its index, too", heard == WM_SYSCOMMAND && heard_mp1 == SC_HELPINDEX, TRUE );
    command( a, SC_HELPEXTENDED );
    equal( "and what it says of the window", heard == WM_SYSCOMMAND && heard_mp1 == SC_HELPEXTENDED, TRUE );
    memset( &init, 0, sizeof( init ) );
    init.cb = sizeof( init );
    help = WinCreateHelpInstance( hab, &init );
    WinAssociateHelpInstance( help, client );
    WinAssociateHelpInstance( help, a );
    WinSendMsg( help, HM_SET_ACTIVE_WINDOW, MPFROMHWND( client ), MPFROMHWND( a ) );
    command( a, SC_HELPKEYS );
    equal( "with a help instance it asks for the keys' panel", (LONG)heard, HM_QUERY_KEYS_HELP );
    WinDestroyHelpInstance( help );
    WinDestroyWindow( owned );
    WinDestroyWindow( b );
    WinDestroyWindow( a );
}

static LONG arrives( HWND hwnd, ULONG msg )
{
    heard = 0;
    WinSendMsg( hwnd, msg, MPFROMLONG( 0x12345678 ), MPFROMLONG( 0x76543210 ) );
    if( heard != msg || heard_mp1 != 0x12345678 || heard_mp2 != 0x76543210 ) return FALSE;
    heard = 0;
    WinPostMsg( hwnd, msg, MPFROMLONG( 0x12345678 ), MPFROMLONG( 0x76543210 ) );
    empty_queue();
    return heard == msg && heard_mp1 == 0x12345678 && heard_mp2 == 0x76543210;
}

static void sent_by_programs( void )
{
    HWND client, frame = std_window( "Class", "Receiver", 0, FCF_TITLEBAR, &client );

    equal( "WM_SYSVALUECHANGED arrives as it was sent", arrives( client, WM_SYSVALUECHANGED ), TRUE );
    equal( "WM_PAINTCLIPBOARD", arrives( client, WM_PAINTCLIPBOARD ), TRUE );
    equal( "WM_SIZECLIPBOARD", arrives( client, WM_SIZECLIPBOARD ), TRUE );
    equal( "WM_HSCROLLCLIPBOARD", arrives( client, WM_HSCROLLCLIPBOARD ), TRUE );
    equal( "WM_VSCROLLCLIPBOARD", arrives( client, WM_VSCROLLCLIPBOARD ), TRUE );
    WinDestroyWindow( frame );
}

int main( void )
{
    HMQ hmq;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)"Class", WndProc, CS_SIZEREDRAW, 0 );
    without_procedure();
    dialog_without_procedure();
    class_styles();
    made_in_a_state();
    system_commands();
    sent_by_programs();
    printf( "pm_class_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
