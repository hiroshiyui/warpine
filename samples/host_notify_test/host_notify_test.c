/* SPDX-License-Identifier: GPL-3.0-or-later */
/* host_notify_test - notifications on the host's desktop (ADR-0171 step
 * 2): WrpNotifyHost (ADR-0246), from a PM program, 32-bit or WE. Each
 * check prints an ok / FAIL line, then "done N/M".
 *
 * "host_notify_test" (the default), with a host notification service on
 * the session bus: the summary is required, a notification is shown with
 * and without a body, and with an icon (a handle that is no icon
 * refused), with actions (the fake host chooses the first and then closes
 * it, both arriving as WM_WRPHOSTNOTE with the program's pointer; actions
 * without a window, an odd list or too many refused), a flag or a size
 * that is none refused, and past 20 in 10 s the session refuses
 * more with ERROR_BUSY.
 *
 * "host_notify_test none", with no session bus or with
 * WARPINE_NOTIFICATIONS=desktop: ERROR_NOT_SUPPORTED (the caller may show
 * it its own way).
 *
 * "host_notify_test nowhere", with WARPINE_NOTIFICATIONS=host and no
 * session bus: ERROR_GEN_FAILURE (shown nowhere, ADR-0171 step 3).
 *
 * "host_notify_test one", on a real desktop (ci/check_desktop.sh): a
 * notification, one with an icon (utilities-terminal) and one with two
 * actions, Open and Later; it then waits up to 30 s for the person at the
 * desktop to choose one or close it, and prints what came back
 * ("host_notify_test: event: ...", or "no event"): not a check, as the
 * script cannot click. */
#define INCL_DOS
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* The session's limit (ADR-0171). */
#define SESSION_LIMIT 20

static int passed, total;

static void check( const char *what, int ok );

/* Show one with an icon, actions, a window and a value for it, as given. */
static APIRET notify( const char *summary, const char *body, HPOINTER icon, const char *actions, HWND hwnd, ULONG_PTR user )
{
    WRPHOSTNOTE note = { sizeof( note ), 0, summary, body, actions, icon, hwnd, user };
    return WrpNotifyHost( &note );
}

/* Nothing but its texts. */
static APIRET plain( const char *summary, const char *body )
{
    return notify( summary, body, NULLHANDLE, NULL, NULLHANDLE, 0 );
}

/* The events WM_WRPHOSTNOTE brought: mp1, the kind and the value. */
static ULONG_PTR ev_user[4];
static ULONG events, ev_kind[4], ev_value[4];

static MRESULT EXPENTRY note_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_WRPHOSTNOTE && events < 4 ) {
        ev_user[events] = (ULONG_PTR)mp1;
        ev_kind[events] = SHORT1FROMMP( mp2 );
        ev_value[events++] = SHORT2FROMMP( mp2 );
        return( 0 );
    }
    if( msg == WM_TIMER ) {
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* What the program knows its notification by: a pointer, in a WE program
 * one past 4 GB as well. */
static ULONG_PTR MINE = (ULONG_PTR)0x123456789ABCDEF0ULL;

/* Actions, their events and the refusals (ADR-0171 addendum). */
static void action_checks( HAB hab )
{
    HWND hwnd;
    QMSG qmsg;
    WinRegisterClass( hab, "NoteEvents", note_proc, 0, 0 );
    hwnd = WinCreateWindow( HWND_OBJECT, "NoteEvents", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    check( "actions without a window are refused",
           notify( "Act", NULL, NULLHANDLE, "ok\0Open\0", NULLHANDLE, 0 ) == ERROR_INVALID_PARAMETER );
    check( "an action without its label is refused",
           notify( "Act", NULL, NULLHANDLE, "ok\0", hwnd, 0 ) == ERROR_INVALID_PARAMETER );
    check( "more than four actions are refused",
           notify( "Act", NULL, NULLHANDLE, "a\0A\0b\0B\0c\0C\0d\0D\0e\0E\0", hwnd, 0 ) == ERROR_INVALID_PARAMETER );
    check( "one with actions is shown",
           notify( "Act", "choose", NULLHANDLE, "ok\0Open\0later\0Later\0", hwnd, MINE ) == NO_ERROR );
    /* Its two events, or 10 s. */
    WinStartTimer( hab, hwnd, 1, 10000 );
    while( events < 2 && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinStopTimer( hab, hwnd, 1 );
    printf( "host_notify_test: %lu events\n", events );
    check( "its first action chosen arrives",
           events >= 1 && ev_user[0] == MINE && ev_kind[0] == WRPNOTE_ACTION && ev_value[0] == 1 );
    check( "then its closing, dismissed",
           events >= 2 && ev_user[1] == MINE && ev_kind[1] == WRPNOTE_CLOSED && ev_value[1] == 2 );
    WinDestroyWindow( hwnd );
}

/* On a real desktop: a notification with actions, and what the person
 * at it does with it, printed (ci/check_desktop.sh's summary keeps it). */
#define DESKTOP_WAIT_MS 30000
static void desktop_actions( HAB hab )
{
    static const char *labels[] = { "?", "Open", "Later" };
    static const char *reasons[] = { "?", "expired", "dismissed", "closed by the program", "other" };
    HWND  hwnd;
    QMSG  qmsg;
    ULONG i;
    APIRET rc;
    WinRegisterClass( hab, "NoteEvents", note_proc, 0, 0 );
    hwnd = WinCreateWindow( HWND_OBJECT, "NoteEvents", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    rc = notify( "Warpine", "Choose Open or Later (ci/check_desktop.sh waits 30 s)", NULLHANDLE, "open\0Open\0later\0Later\0", hwnd, 55 );
    printf( "host_notify_test: with actions: WrpNotifyHost gave %lu\n", rc );
    check( "the host shows one with actions", rc == NO_ERROR );
    fflush( stdout );
    if( rc == NO_ERROR ) {
        WinStartTimer( hab, hwnd, 1, DESKTOP_WAIT_MS );
        while( events < 2 && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
        WinStopTimer( hab, hwnd, 1 );
        if( events == 0 ) printf( "host_notify_test: event: none in 30 s\n" );
        for( i = 0; i < events; i++ ) {
            if( ev_kind[i] == WRPNOTE_ACTION )
                printf( "host_notify_test: event: action %lu chosen (%s)\n", ev_value[i],
                        labels[ ev_value[i] < 3 ? ev_value[i] : 0 ] );
            else if( ev_kind[i] == WRPNOTE_CLOSED )
                printf( "host_notify_test: event: closed, reason %lu (%s)\n", ev_value[i],
                        reasons[ ev_value[i] < 5 ? ev_value[i] : 0 ] );
            else
                printf( "host_notify_test: event: kind %lu, value %lu\n", ev_kind[i], ev_value[i] );
        }
    }
    WinDestroyWindow( hwnd );
}

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "host_notify_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
}

int main( int argc, char **argv )
{
    HAB    hab = WinInitialize( 0 );
    HMQ    hmq = WinCreateMsgQueue( hab, 0 );
    const char *mode = argc > 1 ? argv[ 1 ] : "";
    int    shown, i;
    APIRET rc = NO_ERROR;

    check( "a PM program", hmq != NULLHANDLE );
    check( "no summary is refused", plain( NULL, "body" ) == ERROR_INVALID_PARAMETER );
    check( "an empty summary is refused", plain( "", NULL ) == ERROR_INVALID_PARAMETER );
    {
        WRPHOSTNOTE note = { sizeof( note ), 1, "Flags", NULL, NULL, NULLHANDLE, NULLHANDLE, 0 };
        check( "a flag is refused", WrpNotifyHost( &note ) == ERROR_INVALID_PARAMETER );
        note.fl = 0;
        note.cb -= 4;
        check( "a record too short is refused", WrpNotifyHost( &note ) == ERROR_INVALID_PARAMETER );
    }
    if( strcmp( mode, "none" ) == 0 ) {
        check( "not shown on the host: the caller's to show",
               plain( "Warpine test", "nobody listens" ) == ERROR_NOT_SUPPORTED );
    } else if( strcmp( mode, "nowhere" ) == 0 ) {
        check( "only the host's, which failed: shown nowhere",
               plain( "Warpine test", "nobody listens" ) == ERROR_GEN_FAILURE );
    } else if( strcmp( mode, "one" ) == 0 ) {
        rc = plain( "Warpine", "A notification from host_notify_test (ci/check_desktop.sh)" );
        printf( "host_notify_test: WrpNotifyHost gave %lu\n", rc );
        check( "the host shows a notification", rc == NO_ERROR );
        {
            HPOINTER icon = WrpLoadIcon( "utilities-terminal", 32 );
            rc = icon != NULLHANDLE
               ? notify( "Warpine", "With an icon: a terminal (ci/check_desktop.sh)", icon, NULL, NULLHANDLE, 0 )
               : ERROR_FILE_NOT_FOUND;
            printf( "host_notify_test: with an icon: WrpNotifyHost gave %lu\n", rc );
            check( "the host shows one with an icon", rc == NO_ERROR );
            if( icon != NULLHANDLE ) WinDestroyPointer( icon );
        }
        desktop_actions( hab );
    } else {
        /* "Grö\xE1e" in codepage 437: o-umlaut 0x94, sharp s 0xE1. */
        check( "a notification is shown",
               plain( "Warpine test", "Gr\x94\xE1" "e <b>&</b>" ) == NO_ERROR );
        check( "one without a body too", plain( "No body", NULL ) == NO_ERROR );
        {
            HPOINTER icon = WrpLoadIcon( "utilities-terminal", 32 );
            check( "one with an icon", icon != NULLHANDLE && notify( "With icon", NULL, icon, NULL, NULLHANDLE, 0 ) == NO_ERROR );
            check( "a handle that is no icon is refused",
                   notify( "Bad icon", NULL, (HPOINTER)0x1234, NULL, NULLHANDLE, 0 ) == ERROR_INVALID_PARAMETER );
            WinDestroyPointer( icon );
        }
        action_checks( hab );
        for( shown = 4; shown < SESSION_LIMIT + 5; shown++ ) {
            rc = plain( "Many", "one of many" );
            if( rc != NO_ERROR ) break;
        }
        printf( "host_notify_test: %d shown before %lu\n", shown, rc );
        check( "past the session's limit ERROR_BUSY", shown == SESSION_LIMIT && rc == ERROR_BUSY );
        for( i = 0; i < 3; i++ ) rc = plain( "Still", NULL );
        check( "and it stays so within the window", rc == ERROR_BUSY );
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "host_notify_test: done %d/%d\n", passed, total );
    return passed == total ? 0 : 1;
}
