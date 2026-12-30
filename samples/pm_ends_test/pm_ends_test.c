/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_ends_test.c - what one part of a program holds goes when that part
 * ends (ADR-0249): nothing is left waiting for what cannot come.
 *
 *   - The mouse capture: a thread's (HWND_THREADCAPTURE) gets messages for
 *     no window, in the screen's coordinates; another window or thread
 *     cannot take it or give it up; it goes with its window and with its
 *     thread, and a WM_MOUSEMOVE follows its release.
 *   - WinLockWindowUpdate: the lock of a thread that ends is no lock.
 *   - A dialog without its template is no dialog: WinDlgBox returns
 *     DID_ERROR at once and leaves the owner enabled.
 *   - WM_QUIT ends a message box and a dialog's own loop, and is there
 *     again for the program's loop, with its parameters.
 *
 * The script moves the pointer over the window while the program waits for
 * mouse messages. Each check is written to stdout:
 *
 *   pm_ends_test: <name>: ok
 *   pm_ends_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_ends_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WINERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#ifdef __WATCOMC__
/* Not in Open Watcom's headers, though in its import library. */
BOOL APIENTRY WinGetDlgMsg( HWND hwndDlg, PQMSG pqmsg );
#endif

#define NO_DIALOG    4711           /* no such RT_DIALOG */
#define STACK_SIZE   32768
#define ID_STAGE     1
#define STAGE_MS     200
#define MOUSE_POLLS  40             /* 8 s for the script's pointer */
#define QUIT_VALUE   77

static HAB  hab;
static HMQ  main_hmq;
static HWND frame, client, one, two;
static int  n_checks, n_passed, stage, polls;
static LONG moves_to_client;        /* WM_MOUSEMOVE at the client */
static LONG thread_moves;           /* ... for no window, to this thread */
static LONG thread_at_pointer;      /* ... in the screen's coordinates */

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *name, LONG got, LONG want )
{
    char line[200];
    n_checks++;
    if( got == want ) n_passed++;
    if( got == want ) sprintf( line, "pm_ends_test: %s: ok\r\n", name );
    else sprintf( line, "pm_ends_test: %s: FAIL got %ld want %ld\r\n", name, (long)got, (long)want );
    write_stdout( line );
}

static LONG last_error( void ) { return ERRORIDERROR( WinGetLastError( hab ) ); }

/* A thread with a queue of its own, which does `what` and ends. */
#define CAPTURES     1
#define LOCKS        2
#define GIVES_UP     3              /* tries to release this thread's capture */
static LONG thread_result;

static void APIENTRY other_thread( ULONG what )
{
    HAB  h = WinInitialize( 0 );
    HMQ  q = WinCreateMsgQueue( h, 0 );

    switch( what ) {
    case CAPTURES:
        thread_result = WinSetCapture( HWND_DESKTOP, HWND_THREADCAPTURE );
        break;
    case LOCKS:
        thread_result = WinLockWindowUpdate( HWND_DESKTOP, one );
        break;
    case GIVES_UP:
        thread_result = WinSetCapture( HWND_DESKTOP, NULLHANDLE );
        break;
    }
    /* A thread that captured leaves its queue to the system: it ends. */
    if( what != CAPTURES ) WinDestroyMsgQueue( q );
    DosExit( EXIT_THREAD, 0 );
}

static LONG run_thread( ULONG what )
{
    TID tid;
    thread_result = -1;
    if( DosCreateThread( &tid, (PFNTHREAD)other_thread, what, 0, STACK_SIZE ) != NO_ERROR ) return -2;
    DosWaitThread( &tid, DCWW_WAIT );
    return thread_result;
}

static void capture_checks( void )
{
    check( "no capture at first", WinQueryCapture( HWND_DESKTOP ), NULLHANDLE );
    check( "WinSetCapture to a window", WinSetCapture( HWND_DESKTOP, one ), TRUE );
    check( "  WinQueryCapture", WinQueryCapture( HWND_DESKTOP ) == one, TRUE );
    check( "  the same window again", WinSetCapture( HWND_DESKTOP, one ), TRUE );
    check( "  another window cannot take it", WinSetCapture( HWND_DESKTOP, two ), FALSE );
    check( "  nor this thread", WinSetCapture( HWND_DESKTOP, HWND_THREADCAPTURE ), FALSE );
    check( "  nor can another thread give it up", run_thread( GIVES_UP ), FALSE );
    check( "  it is still the window's", WinQueryCapture( HWND_DESKTOP ) == one, TRUE );
    WinDestroyWindow( one );
    check( "a window destroyed gives it up", WinQueryCapture( HWND_DESKTOP ), NULLHANDLE );
    one = WinCreateWindow( client, WC_STATIC, "", WS_VISIBLE, 10, 10, 50, 50, client, HWND_TOP, 1, NULL, NULL );
    check( "WinSetCapture to the desktop fails", WinSetCapture( HWND_DESKTOP, HWND_DESKTOP ), FALSE );
    check( "  PMERR_INVALID_HWND", last_error(), PMERR_INVALID_HWND );
    check( "WinSetCapture to a thread, which ends", run_thread( CAPTURES ), TRUE );
    check( "  this thread can take it now", WinSetCapture( HWND_DESKTOP, HWND_THREADCAPTURE ), TRUE );
    check( "  no window has it", WinQueryCapture( HWND_DESKTOP ), NULLHANDLE );
}

static void lock_and_dialog_checks( void )
{
    static USHORT nothing[8];       /* a DLGTEMPLATE of no bytes */
    HWND dlg;

    check( "WinLockWindowUpdate by a thread that ends", run_thread( LOCKS ), TRUE );
    check( "  another window can be locked", WinLockWindowUpdate( HWND_DESKTOP, two ), TRUE );
    check( "  and unlocked", WinLockWindowUpdate( HWND_DESKTOP, NULLHANDLE ), TRUE );
    check( "WinDlgBox without a template",
           WinDlgBox( HWND_DESKTOP, frame, WinDefDlgProc, NULLHANDLE, NO_DIALOG, NULL ), DID_ERROR );
    check( "  PMERR_RESOURCE_NOT_FOUND", last_error(), PMERR_RESOURCE_NOT_FOUND );
    check( "  the owner is enabled", WinIsWindowEnabled( frame ), TRUE );
    dlg = WinLoadDlg( HWND_DESKTOP, frame, WinDefDlgProc, NULLHANDLE, NO_DIALOG, NULL );
    check( "WinLoadDlg without one", dlg, NULLHANDLE );
    check( "  PMERR_RESOURCE_NOT_FOUND", last_error(), PMERR_RESOURCE_NOT_FOUND );
    dlg = WinCreateDlg( HWND_DESKTOP, frame, WinDefDlgProc, (PDLGTEMPLATE)nothing, NULL );
    check( "WinCreateDlg from an empty one", dlg, NULLHANDLE );
}

static void next_stage( HWND hwnd )
{
    polls++;
    switch( stage ) {
    case 0:
        capture_checks();
        stage = 1; polls = 0;
        break;
    case 1:
        /* The script moves the pointer: messages for no window. */
        if( thread_moves == 0 && polls < MOUSE_POLLS ) return;
        check( "a captured thread gets WM_MOUSEMOVE for no window", thread_moves > 0, TRUE );
        check( "  in the screen's coordinates", thread_at_pointer, thread_moves );
        check( "the thread gives it up", WinSetCapture( HWND_DESKTOP, NULLHANDLE ), TRUE );
        moves_to_client = 0;
        stage = 2; polls = 0;
        break;
    case 2:
        if( moves_to_client == 0 && polls < MOUSE_POLLS ) return;
        check( "a WM_MOUSEMOVE follows, for the window under the pointer", moves_to_client > 0, TRUE );
        lock_and_dialog_checks();
        stage = 3;
        WinPostQueueMsg( main_hmq, WM_QUIT, MPFROMLONG( QUIT_VALUE ), 0 );
        WinMessageBox( HWND_DESKTOP, frame, "WM_QUIT ends this box", "pm_ends_test", 0, MB_OK | MB_MOVEABLE );
        check( "WM_QUIT ends a message box", TRUE, TRUE );
        WinStopTimer( hab, hwnd, ID_STAGE );
        break;
    }
}

/* The dialog in a template, as the PM Reference has DLGTITEM. */
#pragma pack( push, 1 )
struct item {
    USHORT status, children, class_length, offClassName, text_length, offText;
    ULONG  flStyle;
    SHORT  x, y, cx, cy;
    USHORT id, offPresParams, offCtlData;
};
#pragma pack( pop )

/* A dialog of the smallest template: a frame without controls. */
static HWND small_dialog( void )
{
#pragma pack( push, 1 )
    static struct { USHORT head[7]; struct item item; } t;
#pragma pack( pop )
    t.head[0] = sizeof( t );        /* cbTemplate */
    t.head[2] = 850;                /* codepage */
    t.head[3] = sizeof( t.head );   /* offadlgti */
    t.head[4] = 1;                  /* fsTemplateStatus */
    t.head[5] = 0xFFFF;
    t.head[6] = 0xFFFF;             /* no presentation parameters */
    t.item.offClassName = 1;        /* WC_FRAME, by its number */
    t.item.flStyle = WS_VISIBLE | FS_DLGBORDER;
    t.item.x = t.item.y = 20;
    t.item.cx = t.item.cy = 60;
    t.item.offPresParams = t.item.offCtlData = 0xFFFF;
    return WinCreateDlg( HWND_DESKTOP, frame, WinDefDlgProc, (PDLGTEMPLATE)&t, NULL );
}

static MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        next_stage( hwnd );
        return 0;
    case WM_MOUSEMOVE:
        moves_to_client++;
        break;
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;
    QMSG  qmsg;
    HWND  dlg;
    BOOL  going;
    char  line[80];

    hab = WinInitialize( 0 );
    main_hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "EndsTest", client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "EndsTest", "pm_ends_test", 0, NULLHANDLE, 0, &client );
    one = WinCreateWindow( client, WC_STATIC, "", WS_VISIBLE, 10, 10, 50, 50, client, HWND_TOP, 1, NULL, NULL );
    two = WinCreateWindow( client, WC_STATIC, "", WS_VISIBLE, 70, 10, 50, 50, client, HWND_TOP, 2, NULL, NULL );
    WinSetWindowPos( frame, HWND_TOP, 100, 300, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_STAGE, STAGE_MS );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) {
        if( qmsg.hwnd == NULLHANDLE && qmsg.msg == WM_MOUSEMOVE ) {
            thread_moves++;
            if( SHORT1FROMMP( qmsg.mp1 ) == (SHORT)qmsg.ptl.x && SHORT2FROMMP( qmsg.mp1 ) == (SHORT)qmsg.ptl.y )
                thread_at_pointer++;
        }
        WinDispatchMsg( hab, &qmsg );
    }
    check( "  and the program's loop too", stage, 3 );
    check( "  with its parameter", LONGFROMMP( qmsg.mp1 ), QUIT_VALUE );

    dlg = small_dialog();
    check( "WinCreateDlg", dlg != NULLHANDLE, TRUE );
    WinPostQueueMsg( main_hmq, WM_QUIT, MPFROMLONG( QUIT_VALUE + 1 ), 0 );
    do going = WinGetDlgMsg( dlg, &qmsg ); while( going );
    check( "WM_QUIT ends WinGetDlgMsg", qmsg.msg, WM_QUIT );
    check( "  the owner is enabled", WinIsWindowEnabled( frame ), TRUE );
    qmsg.mp1 = 0;
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    check( "  and is there again", LONGFROMMP( qmsg.mp1 ), QUIT_VALUE + 1 );
    WinDestroyWindow( dlg );

    sprintf( line, "pm_ends_test: done %d/%d\r\n", n_passed, n_checks );
    write_stdout( line );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( main_hmq );
    WinTerminate( hab );
    return 0;
}
