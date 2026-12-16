/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * pm_xclip_test — the clipboard between programs (ADR-0108 addendum
 * 2026-12-15).
 *
 * The program starts itself again as a child (the argument "child" in
 * pib_pchcmd, never in argv). Each program has an entry field. One puts
 * text on the clipboard, says so in named shared memory, and the other
 * reads it at once, without waiting for anything else: a clipboard call
 * returns only once the session has taken the text.
 *
 *   - A: WinSetClipbrdData(CF_TEXT); its own WinQueryClipbrdData gives
 *     its handle back. B: EM_PASTE gives A's text.
 *   - B: EM_COPY of its entry field's text. A: EM_PASTE gives it, and
 *     WinQueryClipbrdData no longer gives A's old handle, but one holding
 *     B's text (round eight P4).
 *   - A: two texts one after the other. B: EM_PASTE gives the second.
 *
 * Each check is written to stdout:
 *
 *   pm_xclip_test: <name>: ok
 *   pm_xclip_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_xclip_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define SHARED_NAME "\\SHAREMEM\\WARPINE_XCLIP"
#define ID_POLL     1
#define ID_ENTRY    10
#define POLL_MS     100
#define WAIT_POLLS  100           /* 10 s for the other program */
#define TEXT_MAX    64

#define TEXT_A      "Alpha from A"
#define TEXT_B      "Bravo from B"
#define TEXT_ONE    "first of two"
#define TEXT_TWO    "second of two"

typedef struct {
    LONG child_ready;
    LONG a_set;                 /* 1: TEXT_A set, 2: TEXT_ONE then TEXT_TWO */
    LONG b_pasted;              /* the a_set B has pasted */
    char b_text[TEXT_MAX];      /* what it pasted */
    LONG b_copy;                /* A asks B to copy TEXT_B */
    LONG b_copied;
    LONG stop;
    LONG child_done;
} SHARED;

static HAB     hab;
static HWND    frame, client, entry;
static SHARED *sh;
static int     is_child;
static int     step = 0;
static int     waited = 0;
static ULONG   a_handle = 0;            /* A's CF_TEXT memory for TEXT_A */
static int     n_checks = 0, n_passed = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void report( const char *what, BOOL ok, const char *got, const char *want )
{
    char line[200];
    if( ok ) {
        sprintf( line, "pm_xclip_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_xclip_test: %s: FAIL got %s want %s\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static void check( const char *what, LONG got, LONG want )
{
    char g[16], w[16];
    sprintf( g, "%ld", got );
    sprintf( w, "%ld", want );
    report( what, got == want, g, w );
}

static void check_str( const char *what, const char *got, const char *want )
{
    report( what, strcmp( got, want ) == 0, got[0] ? got : "(nothing)", want );
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *arguments( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static APIRET start_child( void )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    int         n;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return 1;
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    n = strlen( me ) + 1;
    strcpy( args + n, "child" );
    return DosExecPgm( NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me );
}

/* Put `s` on the clipboard as CF_TEXT, in giveable shared memory as a PM
 * program does; its handle, or 0. */
static ULONG put_text( const char *s )
{
    PVOID p;
    BOOL  ok;
    if( DosAllocSharedMem( &p, NULL, strlen( s ) + 1,
                           PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE ) != NO_ERROR ) return 0;
    strcpy( (char *)p, s );
    if( !WinOpenClipbrd( hab ) ) return 0;
    WinEmptyClipbrd( hab );
    ok = WinSetClipbrdData( hab, (ULONG)p, CF_TEXT, CFI_POINTER );
    WinCloseClipbrd( hab );
    return ok ? (ULONG)p : 0;
}

/* The clipboard's CF_TEXT handle, as WinQueryClipbrdData gives it. */
static ULONG query_text( void )
{
    ULONG h;
    if( !WinOpenClipbrd( hab ) ) return 0;
    h = WinQueryClipbrdData( hab, CF_TEXT );
    WinCloseClipbrd( hab );
    return h;
}

/* The text WinQueryClipbrdData(CF_TEXT)'s handle holds ("" for none),
 * read while the clipboard is open. */
static ULONG query_string( char *out )
{
    ULONG h;
    out[0] = '\0';
    if( !WinOpenClipbrd( hab ) ) return 0;
    h = WinQueryClipbrdData( hab, CF_TEXT );
    if( h != 0 ) {
        strncpy( out, (const char *)h, TEXT_MAX - 1 );
        out[TEXT_MAX - 1] = '\0';
    }
    WinCloseClipbrd( hab );
    return h;
}

/* The entry field's text after pasting into it, emptied first. */
static void paste_into_entry( char *out )
{
    WinSetWindowText( entry, "" );
    WinSendMsg( entry, EM_PASTE, 0, 0 );
    WinQueryWindowText( entry, TEXT_MAX, out );
}

static void finish( void )
{
    sh->stop = 1;
    step = 99;
}

static void parent_poll( void )
{
    char text[TEXT_MAX];

    switch( step ) {
    case 0:
        if( !sh->child_ready ) break;
        a_handle = put_text( TEXT_A );
        check( "WinSetClipbrdData(CF_TEXT) in giveable shared memory", a_handle != 0, TRUE );
        check( "  WinQueryClipbrdData gives the handle back", query_text() == a_handle && a_handle != 0, TRUE );
        sh->a_set = 1;
        step = 1; waited = 0;
        return;
    case 1:
        if( sh->b_pasted != 1 ) break;
        check_str( "the other program's EM_PASTE right after the call gives the text", sh->b_text, TEXT_A );
        sh->b_copy = 1;
        step = 2; waited = 0;
        return;
    case 2:
        if( !sh->b_copied ) break;
        paste_into_entry( text );
        check_str( "EM_PASTE right after the other program's EM_COPY gives its text", text, TEXT_B );
        check( "  WinQueryClipbrdData no longer gives this program's old handle",
               query_text() != a_handle, TRUE );
        check( "  WinQueryClipbrdData gives a handle for the other program's text",
               query_string( text ) != 0, TRUE );
        check_str( "  which holds it", text, TEXT_B );
        check( "two texts one after the other", put_text( TEXT_ONE ) != 0 && put_text( TEXT_TWO ) != 0, TRUE );
        sh->a_set = 2;
        step = 3; waited = 0;
        return;
    case 3:
        if( sh->b_pasted != 2 ) break;
        check_str( "  the other program's EM_PASTE gives the second", sh->b_text, TEXT_TWO );
        finish();
        return;
    case 99:
        if( !sh->child_done && ++waited < WAIT_POLLS ) return;
        WinPostMsg( client, WM_QUIT, 0, 0 );
        return;
    }
    if( ++waited >= WAIT_POLLS ) {
        check( "the other program answered in time (step)", step, -1 );
        finish();
    }
}

static void child_poll( void )
{
    if( sh->stop ) {
        sh->child_done = 1;
        WinPostMsg( client, WM_QUIT, 0, 0 );
        return;
    }
    if( sh->a_set > sh->b_pasted ) {
        LONG set = sh->a_set;
        paste_into_entry( sh->b_text );
        sh->b_pasted = set;
    }
    if( sh->b_copy && !sh->b_copied ) {
        WinSetWindowText( entry, TEXT_B );
        WinSendMsg( entry, EM_SETSEL, MPFROM2SHORT( 0, TEXT_MAX ), 0 );
        WinSendMsg( entry, EM_COPY, 0, 0 );
        sh->b_copied = 1;
    }
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) != ID_POLL ) break;
        if( is_child ) child_poll(); else parent_poll();
        return 0;

    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;
    char  line[64];
    PVOID mem;

    is_child = strcmp( arguments(), "child" ) == 0;
    if( is_child ) {
        if( DosGetNamedSharedMem( &mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
    } else {
        if( DosAllocSharedMem( &mem, (PSZ)SHARED_NAME, sizeof( SHARED ),
                               PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
        memset( mem, 0, sizeof( SHARED ) );
    }
    sh = (SHARED *)mem;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "XClipTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "XClipTest",
                                is_child ? "Clipboard B" : "Clipboard A", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, is_child ? 400 : 40, 400, 300, 120,
                     SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    entry = WinCreateWindow( client, WC_ENTRYFIELD, "", WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL,
                             10, 30, 260, 24, client, HWND_TOP, ID_ENTRY, NULL, NULL );
    WinSendMsg( entry, EM_SETTEXTLIMIT, MPFROMSHORT( TEXT_MAX - 1 ), 0 );
    WinStartTimer( hab, client, ID_POLL, POLL_MS );
    if( is_child ) {
        sh->child_ready = 1;
    } else if( start_child() != NO_ERROR ) {
        write_stdout( "pm_xclip_test: cannot start the child\r\n" );
    }

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    if( !is_child ) {
        sprintf( line, "pm_xclip_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
