/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_utf8_test.c - a PM program in codepage 1208 (UTF-8), under Warpine
 *
 * Run with WARPINE_CODEPAGE=1208 (ADR-0184 step 5, Warpine's own: OS/2 has
 * no UTF-8 process codepage). The message queue starts in 1208 and
 * WinQueryCpList lists it; window text is UTF-8 both ways; a character
 * typed into an entry field comes as one WM_CHAR a UTF-8 byte, which the
 * field puts together. The integration test types 日é into the field;
 * the program reads it back after TYPE_MS.
 *
 * Each check is written to stdout:
 *
 *   pm_utf8_test: <name>: ok
 *   pm_utf8_test: <name>: FAIL
 *
 * followed by "pm_utf8_test: done <passed>/<total>" when the program ends.
 */
#define INCL_WIN
#define INCL_DOSPROCESS
#include <os2.h>
#include <string.h>

#define CP_UTF8     1208
#define ID_ENTRY    100
#define ID_READ     1
#define TYPE_MS     3500

static HAB  hab;
static HMQ  hmq;
static HWND entry;
static int  n_checks = 0;
static int  n_passed = 0;
static int  bytes_seen = 0;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void report( const char *what, BOOL ok )
{
    write_stdout( "pm_utf8_test: " );
    write_stdout( what );
    write_stdout( ok ? ": ok\r\n" : ": FAIL\r\n" );
    n_checks++;
    if( ok ) n_passed++;
}

/* The entry field's subclassed procedure counts the WM_CHARs of bytes
   above ASCII that reach it. */
static PFNWP entry_proc;

static MRESULT EXPENTRY EntryProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CHAR && ( SHORT1FROMMP( mp1 ) & KC_CHAR ) && SHORT1FROMMP( mp2 ) >= 0x80
        && SHORT1FROMMP( mp2 ) <= 0xFF ) {
        bytes_seen++;
    }
    return entry_proc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) == ID_READ ) {
            /* 日é: E6 97 A5, C3 A9 */
            static const char want[] = { (char)0xE6, (char)0x97, (char)0xA5, (char)0xC3, (char)0xA9, 0 };
            char got[32];
            LONG n;
            WinStopTimer( hab, hwnd, ID_READ );
            n = WinQueryWindowText( entry, sizeof( got ), got );
            report( "typed characters read back in UTF-8", n == 5 && strcmp( got, want ) == 0 );
            report( "each byte came as a WM_CHAR of its own", bytes_seen == 5 );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST;
    HWND frame, client;
    QMSG qmsg;
    ULONG cps[64];
    ULONG n, i;
    BOOL listed = FALSE;
    static const char arrow[] = { (char)0xE2, (char)0x86, (char)0x92, ' ', 'x', 0 };
    char back[16];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );

    report( "the queue starts in codepage 1208", WinQueryCp( hmq ) == CP_UTF8 );
    n = WinQueryCpList( hab, 64, cps );
    for( i = 0; i < n && i < 64; i++ ) if( cps[i] == CP_UTF8 ) listed = TRUE;
    report( "WinQueryCpList lists 1208", listed );
    report( "WinSetCp(1208) is accepted", WinSetCp( hmq, CP_UTF8 ) );

    WinRegisterClass( hab, "Utf8Client", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "Utf8Client", "UTF-8", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 40, 400, 400, 160, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE );
    entry = WinCreateWindow( client, WC_ENTRYFIELD, "", WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL,
                             20, 60, 300, 24, client, HWND_TOP, ID_ENTRY, NULL, NULL );
    entry_proc = WinSubclassWindow( entry, EntryProc );

    WinSetWindowText( entry, (PSZ)arrow );
    WinQueryWindowText( entry, sizeof( back ), back );
    report( "window text is UTF-8 both ways", strcmp( back, arrow ) == 0 );
    WinSetWindowText( entry, "" );
    WinSetFocus( HWND_DESKTOP, entry );
    WinStartTimer( hab, client, ID_READ, TYPE_MS );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    {
        char line[64];
        char *p = line;
        const char *s = "pm_utf8_test: done ";
        while( *s ) *p++ = *s++;
        *p++ = (char)( '0' + n_passed );
        *p++ = '/';
        *p++ = (char)( '0' + n_checks );
        *p++ = '\r'; *p++ = '\n'; *p = 0;
        write_stdout( line );
    }
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
