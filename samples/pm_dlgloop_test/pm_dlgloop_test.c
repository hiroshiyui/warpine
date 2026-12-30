/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_dlgloop_test.c - the life of a dialog (ADR-0249, round 7c):
 *
 *   - a template without WS_VISIBLE makes a dialog that is not seen and
 *     takes nothing from the active window; WinProcessDlg shows it;
 *   - its owner is searched for: the frame, for a client given as owner;
 *   - WinDismissDlg hides it and enables its owner, FF_DLGDISMISSED is
 *     reset before it runs again;
 *   - the program's own loop (WinGetDlgMsg) disables the owner, too;
 *   - WinDefDlgProc: Esc, a key nobody takes, help, a frame's messages;
 *   - WM_SUBSTITUTESTRING, for WinSubstituteStrings and for the items' texts
 *     before each is made; WinCreateDlg from a template in memory;
 *   - what fails: an identity past 16 bits, an item without a class, a
 *     dialog that is none, a procedure no library gave.
 *
 * Each check is written to stdout as "pm_dlgloop_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_dlgloop_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_ERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "pm_dlgloop_test.h"

/* (Open Watcom's header leaves it out.) */
BOOL APIENTRY WinGetDlgMsg( HWND hwndDlg, PQMSG pqmsg );

#ifndef PMERR_INVALID_PARAMETERS
#define PMERR_INVALID_PARAMETERS 0x1208
#endif

#define WM_END_IT   ( WM_USER + 1 )
#define WM_KILL_IT  ( WM_USER + 2 )
#define VK_NOBODYS  VK_F9

static HAB    hab;
static HMQ    hmq;
static HWND   frame, client;
static int    n_checks, n_passed;
static PFNWP  old_frame, old_field;

static LONG   seen_in_loop, owner_in_loop, focus_in_loop, command, source;
static CHAR   created_with[40], answer[20];
static int    keys_of_frame, asked_for_text, helped;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_dlgloop_test: %s: ok\n", name );
    } else {
        printf( "pm_dlgloop_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

/* The error of the last call. */
static LONG error( void )
{
    return( (LONG)ERRORIDERROR( WinGetLastError( hab ) ) );
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS   hps;
    RECTL rcl;

    if( msg == WM_PAINT ) {
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

MRESULT EXPENTRY frame_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CHAR && SHORT2FROMMP( mp2 ) == VK_NOBODYS ) keys_of_frame++;
    return( old_frame( hwnd, msg, mp1, mp2 ) );
}

MRESULT EXPENTRY field_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_QUERYWINDOWPARAMS ) asked_for_text++;
    return( old_field( hwnd, msg, mp1, mp2 ) );
}

/* An item of the program's own: the text it is made with. */
MRESULT EXPENTRY own_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    PCREATESTRUCT cs;

    if( msg == WM_CREATE ) {
        cs = (PCREATESTRUCT)PVOIDFROMMP( mp2 );
        strncpy( created_with, cs->pszText != NULL ? (const char *)cs->pszText : "none", sizeof( created_with ) - 1 );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

BOOL EXPENTRY help_hook( HAB h, SHORT mode, USHORT topic, USHORT sub, PRECTL prcl )
{
    (void)h; (void)mode; (void)sub; (void)prcl;
    helped = topic;
    return( TRUE );
}

MRESULT EXPENTRY dialog_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        /* (Not the first field, which has it otherwise.) */
        WinSetFocus( HWND_DESKTOP, WinWindowFromID( hwnd, ID_FIELD ) );
        return( MRFROMLONG( TRUE ) );
    case WM_SUBSTITUTESTRING:
        /* One buffer for all. */
        if( SHORT1FROMMP( mp1 ) == 9 ) return( 0 );
        sprintf( answer, "<%u>", (unsigned)SHORT1FROMMP( mp1 ) );
        return( MRFROMP( answer ) );
    case WM_END_IT:
        /* Once there is nothing left to read, the dialog is there. */
        if( LONGFROMMP( mp2 ) > 0 ) {
            WinPostMsg( hwnd, WM_END_IT, mp1, MPFROMLONG( LONGFROMMP( mp2 ) - 1 ) );
            return( 0 );
        }
        seen_in_loop = (LONG)WinIsWindowVisible( hwnd );
        owner_in_loop = (LONG)WinIsWindowEnabled( frame );
        focus_in_loop = WinQueryWindowUShort( WinQueryFocus( HWND_DESKTOP ), QWS_ID );
        WinDismissDlg( hwnd, LONGFROMMP( mp1 ) );
        return( 0 );
    case WM_KILL_IT:
        WinDestroyWindow( hwnd );
        return( 0 );
    case WM_COMMAND:
        command = SHORT1FROMMP( mp1 );
        source = SHORT1FROMMP( mp2 );
        return( 0 );
    }
    return( WinDefDlgProc( hwnd, msg, mp1, mp2 ) );
}

static HWND load( HWND parent, HWND owner, ULONG id )
{
    return( WinLoadDlg( parent, owner, dialog_proc, NULLHANDLE, id, NULL ) );
}

static void key( HWND hwnd, USHORT vk )
{
    WinSendMsg( hwnd, WM_CHAR, MPFROM2SHORT( KC_VIRTUALKEY, 1 ), MPFROM2SHORT( 0, vk ) );
}

/* Whatever waits, given to its window. */
static void empty_queue( void )
{
    QMSG qmsg;

    while( WinPeekMsg( hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE ) ) WinDispatchMsg( hab, &qmsg );
}

static void making( void )
{
    HWND dlg;

    dlg = load( HWND_DESKTOP, client, ID_HIDDEN );
    equal( "a dialog without WS_VISIBLE is not seen", (LONG)WinIsWindowVisible( dlg ), 0 );
    equal( "and the active window stays", (LONG)( WinQueryActiveWindow( HWND_DESKTOP ) == frame ), 1 );
    equal( "its owner is the client's frame", (LONG)( WinQueryWindow( dlg, QW_OWNER ) == frame ), 1 );
    WinDestroyWindow( dlg );

    dlg = load( client, client, ID_SHOWN );
    equal( "in the client there is none above it", (LONG)WinQueryWindow( dlg, QW_OWNER ), 0 );
    WinDestroyWindow( dlg );

    dlg = load( HWND_DESKTOP, frame, ID_SHOWN );
    equal( "one with WS_VISIBLE is seen", (LONG)WinIsWindowVisible( dlg ), 1 );
    equal( "and active", (LONG)( WinQueryActiveWindow( HWND_DESKTOP ) == dlg ), 1 );
    equal( "dismissed without a loop", (LONG)WinDismissDlg( dlg, 3 ), 1 );
    equal( "it is hidden", (LONG)WinIsWindowVisible( dlg ), 0 );
    equal( "and its owner active", (LONG)( WinQueryActiveWindow( HWND_DESKTOP ) == frame ), 1 );
    WinDestroyWindow( dlg );

    equal( "an identity past 16 bits is none", (LONG)load( HWND_DESKTOP, frame, 0x10000UL + ID_SHOWN ), 0 );
    equal( "which is the error", error(), PMERR_RESOURCE_NOT_FOUND );
    equal( "an item without a class: no dialog", (LONG)load( HWND_DESKTOP, frame, ID_NOCLASS ), 0 );
    equal( "with its error", error(), PMERR_ATOM_NAME_NOT_FOUND );
    equal( "a client is not dismissed", (LONG)WinDismissDlg( client, 1 ), 0 );
    equal( "as it is no dialog", error(), PMERR_INVALID_HWND );
}

static void loops( void )
{
    HWND   dlg = load( HWND_DESKTOP, client, ID_HIDDEN );
    USHORT flags;
    QMSG   qmsg;
    int    n;

    WinPostMsg( dlg, WM_END_IT, MPFROMLONG( 41 ), MPFROMLONG( 5 ) );
    equal( "the loop's answer", (LONG)WinProcessDlg( dlg ), 41 );
    equal( "the dialog was seen in it", seen_in_loop, 1 );
    equal( "its owner was disabled", owner_in_loop, 0 );
    equal( "it is hidden after it", (LONG)WinIsWindowVisible( dlg ), 0 );
    equal( "and its owner enabled", (LONG)WinIsWindowEnabled( frame ), 1 );

    flags = WinQueryWindowUShort( dlg, QWS_FLAGS );
    equal( "it says that it was dismissed", flags & FF_DLGDISMISSED, FF_DLGDISMISSED );
    equal( "the focus set in WM_INITDLG was there in it", focus_in_loop, ID_FIELD );
    seen_in_loop = 0;
    equal( "so another loop ends at once", (LONG)WinProcessDlg( dlg ), 41 );
    equal( "with nothing to see", seen_in_loop, 0 );
    WinSetWindowUShort( dlg, QWS_FLAGS, (USHORT)( flags & ~FF_DLGDISMISSED ) );
    WinPostMsg( dlg, WM_END_IT, MPFROMLONG( 42 ), MPFROMLONG( 5 ) );
    equal( "with the flag reset it runs again", (LONG)WinProcessDlg( dlg ), 42 );
    equal( "and is seen", seen_in_loop, 1 );

    /* The program's own loop. */
    WinSetWindowUShort( dlg, QWS_FLAGS, (USHORT)( WinQueryWindowUShort( dlg, QWS_FLAGS ) & ~FF_DLGDISMISSED ) );
    WinShowWindow( dlg, TRUE );
    WinPostMsg( dlg, WM_END_IT, MPFROMLONG( 43 ), MPFROMLONG( 1 ) );
    owner_in_loop = 1;
    for( n = 0; WinGetDlgMsg( dlg, &qmsg ); n++ ) WinDispatchMsg( hab, &qmsg );
    equal( "a loop of the program's own ends", (LONG)( n > 0 ), 1 );
    equal( "its owner was disabled in it", owner_in_loop, 0 );
    equal( "and is not after it", (LONG)WinIsWindowEnabled( frame ), 1 );
    WinDestroyWindow( dlg );

    /* Destroyed in its loop instead of dismissed. */
    dlg = load( HWND_DESKTOP, client, ID_HIDDEN );
    WinPostMsg( dlg, WM_KILL_IT, 0, 0 );
    equal( "destroyed in its loop", (LONG)WinProcessDlg( dlg ), DID_CANCEL );
    equal( "its owner is enabled", (LONG)WinIsWindowEnabled( frame ), 1 );
}

static void defaults( void )
{
    HWND  dlg = load( HWND_DESKTOP, client, ID_HIDDEN );
    HWND  field = WinWindowFromID( dlg, ID_NUMBER );
    SHORT value = 0;

    WinShowWindow( dlg, TRUE );
    empty_queue();
    command = source = -1;
    key( dlg, VK_ESC );
    empty_queue();
    equal( "Esc cancels", command, DID_CANCEL );
    equal( "as a push button does", source, CMDSRC_PUSHBUTTON );
    keys_of_frame = 0;
    key( dlg, VK_NOBODYS );
    equal( "a key nobody takes goes to the owner", keys_of_frame, 1 );

    WinSetHook( hab, hmq, HK_HELP, (PFN)help_hook, NULLHANDLE );
    WinSendMsg( dlg, WM_HELP, MPFROMSHORT( 5 ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
    WinReleaseHook( hab, hmq, HK_HELP, (PFN)help_hook, NULLHANDLE );
    equal( "help is asked for the dialog", helped, ID_HIDDEN );
    equal( "its frame controls are counted", (LONG)( LONGFROMMR( WinSendMsg( dlg, WM_QUERYFRAMECTLCOUNT, 0, 0 ) ) > 0 ), 1 );

    old_field = WinSubclassWindow( field, field_proc );
    WinSetDlgItemShort( dlg, ID_NUMBER, 1234, FALSE );
    asked_for_text = 0;
    equal( "an item's number", (LONG)WinQueryDlgItemShort( dlg, ID_NUMBER, &value, TRUE ), 1 );
    equal( "is its text's", value, 1234 );
    equal( "asked of its own procedure", asked_for_text, 1 );
    WinDestroyWindow( dlg );

    equal( "a procedure of the program's is not a library's", (LONG)WinDeleteProcedure( hab, client_proc ), 0 );
}

static void texts( void )
{
    static USHORT memory[2048];
    CHAR         text[40];
    PVOID        res = NULL;
    ULONG        size = 0;
    PDLGTEMPLATE tmpl = (PDLGTEMPLATE)memory;
    HWND         dlg = load( HWND_DESKTOP, client, ID_TEXTS );

    WinQueryDlgItemText( dlg, ID_NUMBER, sizeof( text ), (PSZ)text );
    equal( "an item's text has the procedure's parts", strcmp( text, "<1> of <2>: 100%" ), 0 );
    equal( "an item of the program's class is made with its", strcmp( created_with, "<<3>>" ), 0 );
    WinQueryDlgItemText( dlg, ID_PLAIN, sizeof( text ), (PSZ)text );
    equal( "a text without markers stays", strcmp( text, "50% off" ), 0 );

    equal( "WinSubstituteStrings gives the length", WinSubstituteStrings( dlg, (PCSZ)"a%0b%5c%9d%%e%x", sizeof( text ), (PSZ)text ), 14 );
    equal( "of the text made", strcmp( text, "a<0>b<5>cd%e%x" ), 0 );
    equal( "one too long", WinSubstituteStrings( dlg, (PCSZ)"ab%1cd", 5, (PSZ)text ), 4 );
    equal( "is cut", strcmp( text, "ab<1" ), 0 );
    equal( "a window with no strings to give", WinSubstituteStrings( client, (PCSZ)"a%1b", sizeof( text ), (PSZ)text ), 2 );
    WinDestroyWindow( dlg );

    /* The same template in the program's memory, its second item elsewhere. */
    DosGetResource( NULLHANDLE, RT_DIALOG, ID_TEXTS, &res );
    DosQueryResourceSize( NULLHANDLE, RT_DIALOG, ID_TEXTS, &size );
    equal( "the template is there", (LONG)( res != NULL && size <= sizeof( memory ) ), 1 );
    memcpy( memory, res, ( (PDLGTEMPLATE)res )->cbTemplate );
    tmpl->adlgti[1].id = 77;
    created_with[0] = 0;
    dlg = WinCreateDlg( HWND_DESKTOP, client, dialog_proc, tmpl, NULL );
    equal( "a dialog from memory", (LONG)( dlg != NULLHANDLE ), 1 );
    WinQueryDlgItemText( dlg, 77, sizeof( text ), (PSZ)text );
    equal( "has the template's changed item", strcmp( text, "<1> of <2>: 100%" ), 0 );
    equal( "and its own class's, too", strcmp( created_with, "<<3>>" ), 0 );
    equal( "its owner is searched for as well", (LONG)( WinQueryWindow( dlg, QW_OWNER ) == frame ), 1 );
    WinDestroyWindow( dlg );
    tmpl->cbTemplate = 3;
    equal( "a template that is none", (LONG)WinCreateDlg( HWND_DESKTOP, client, dialog_proc, tmpl, NULL ), 0 );
    equal( "fails so", error(), PMERR_INVALID_PARAMETERS );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_SHELLPOSITION;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)"DlgLoop", client_proc, CS_SIZEREDRAW, 0 );
    WinRegisterClass( hab, (PSZ)"DlgOwn", own_proc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)"DlgLoop", (PSZ)"Dialogs and their loops", 0, NULLHANDLE,
                                1, &client );
    old_frame = WinSubclassWindow( frame, frame_proc );
    empty_queue();
    making();
    loops();
    defaults();
    texts();
    printf( "pm_dlgloop_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
