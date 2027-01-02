/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_mle_scroll_test.c - an MLE with scroll bars (MLS_VSCROLL |
 * MLS_HSCROLL) holding a long text: the Universal Declaration of Human
 * Rights (udhr.txt, bound as a resource, its line ends made CR LF).
 *
 * Checked: MLM_QUERYTEXTLENGTH, MLM_QUERYLINECOUNT, MLM_CHARFROMLINE,
 * MLM_LINEFROMCHAR, MLM_QUERYLINELENGTH, MLM_SETFIRSTCHAR /
 * MLM_QUERYFIRSTCHAR, WM_VSCROLL to the MLE (a line, a page, the slider)
 * and MLN_VSCROLL to the owner, then the same with word wrap, where a
 * long paragraph is several lines.
 *
 * Then the view is left at Article 1 for a GUI script, which clicks the
 * vertical scroll bar's down arrow and, two seconds later, turns the wheel
 * over the text. The view is noted at each MLN_VSCROLL; a timer ends the
 * program and checks that the click moved it a line and the wheel
 * further, and that the wheel's tilt, which the script gives next,
 * scrolled the text sideways (MLN_HSCROLL; round six). Each check is
 * written to stdout:
 *
 *   pm_mle_scroll_test: <name>: ok
 *   pm_mle_scroll_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_mle_scroll_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include "pm_mle_scroll_test.h"

static int   n_checks = 0, n_passed = 0;
static int   n_vscroll = 0, ticks = 0;
/* MLN_HSCROLLs once set up: the wheel's tilt (round six). */
static int   n_hscroll = 0;
static HWND  mle = NULLHANDLE;
static char *text = NULL;
static LONG  at_article1 = 0, first_before = 0;
static BOOL  set_up = FALSE;
/* The first character in view at each MLN_VSCROLL once set up. */
static LONG  seen[16];
static int   n_seen = 0;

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
    char  line[200];
    char *p = append_str( line, "pm_mle_scroll_test: " );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        p = append_long( p, want );
        append_str( p, "\r\n" );
    }
    n_checks++;
    write_stdout( line );
}

#define SEND( m, a, b ) ( (LONG)WinSendMsg( mle, m, MPFROMLONG( a ), MPFROMLONG( b ) ) )

/* The text from its resource, each LF made CR LF, NUL-terminated. */
static char *load_text( void )
{
    PVOID res;
    ULONG size, i, lfs = 0;
    char *out, *p;
    const char *src;

    if( DosGetResource( NULLHANDLE, RT_UDHR, ID_UDHR, &res ) != NO_ERROR ) return NULL;
    DosQueryResourceSize( NULLHANDLE, RT_UDHR, ID_UDHR, &size );
    src = (const char *)res;
    for( i = 0; i < size; i++ ) if( src[i] == '\n' ) lfs++;
    if( DosAllocMem( (PPVOID)&out, size + lfs + 1, PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) {
        DosFreeResource( res );
        return NULL;
    }
    p = out;
    for( i = 0; i < size && src[i]; i++ ) {
        if( src[i] == '\n' ) *p++ = '\r';
        *p++ = src[i];
    }
    *p = '\0';
    DosFreeResource( res );
    return out;
}

/* The text as the MLE counts it, a line break as one character. */
static void join_line_breaks( void )
{
    char *from = text, *to = text;
    for( ; *from; from++ ) if( *from != '\r' ) *to++ = *from;
    *to = '\0';
}

/* The line (counted from 0) that offset `at` is in: the line breaks before it. */
static LONG hard_line_of( LONG at )
{
    LONG i, n = 0;
    for( i = 0; i < at; i++ ) if( text[i] == '\n' ) n++;
    return n;
}

/* The length of the line starting at `at`, without its break. */
static LONG hard_line_len( LONG at )
{
    LONG n = 0;
    while( text[at + n] && text[at + n] != '\n' ) n++;
    return n;
}

static LONG offset_of( const char *s )
{
    char *found = strstr( text, s );
    return found ? (LONG)( found - text ) : -1;
}

static void line_checks( void )
{
    LONG len = (LONG)strlen( text );
    LONG lines = hard_line_of( len ) + 1;
    LONG a30 = offset_of( "Article 30\n" );
    LONG a15 = offset_of( "Article 15\n" );
    LONG body30 = a30 + (LONG)strlen( "Article 30\n\n" );
    LONG l30 = hard_line_of( a30 );
    LONG preamble = offset_of( "Whereas recognition" );
    LONG wrapped_lines, row, row_start;

    at_article1 = offset_of( "Article 1\n" );
    check( "the text loaded", text != NULL && len > 10000, TRUE );
    check( "MLM_QUERYTEXTLENGTH: all of it", SEND( MLM_QUERYTEXTLENGTH, 0, 0 ), len );
    check( "MLM_QUERYLINECOUNT: one per line", SEND( MLM_QUERYLINECOUNT, 0, 0 ), lines );
    check( "MLM_CHARFROMLINE: Article 30", SEND( MLM_CHARFROMLINE, l30, 0 ), a30 );
    check( "MLM_LINEFROMCHAR: within its title", SEND( MLM_LINEFROMCHAR, a30 + 3, 0 ), l30 );
    check( "MLM_QUERYLINELENGTH: the title and its break", SEND( MLM_QUERYLINELENGTH, a30, 0 ),
           (LONG)strlen( "Article 30" ) + 1 );
    check( "MLM_QUERYLINELENGTH: a long line, from a point in it", SEND( MLM_QUERYLINELENGTH, body30 + 10, 0 ),
           hard_line_len( body30 ) - 10 + 1 );
    SEND( MLM_SETSEL, a15, a15 );
    check( "MLM_LINEFROMCHAR(-1): the cursor's line", SEND( MLM_LINEFROMCHAR, -1, 0 ), hard_line_of( a15 ) );

    check( "MLM_SETFIRSTCHAR", SEND( MLM_SETFIRSTCHAR, at_article1 + 4, 0 ), TRUE );
    check( "MLM_QUERYFIRSTCHAR: the character itself", SEND( MLM_QUERYFIRSTCHAR, 0, 0 ), at_article1 + 4 );
    SEND( MLM_SETFIRSTCHAR, at_article1, 0 );
    check( "  or its line's start", SEND( MLM_QUERYFIRSTCHAR, 0, 0 ), at_article1 );
    WinSendMsg( mle, WM_VSCROLL, MPFROMSHORT( 0 ), MPFROM2SHORT( 0, SB_LINEDOWN ) );
    check( "WM_VSCROLL SB_LINEDOWN: a line down", SEND( MLM_QUERYFIRSTCHAR, 0, 0 ),
           SEND( MLM_CHARFROMLINE, hard_line_of( at_article1 ) + 1, 0 ) );
    WinSendMsg( mle, WM_VSCROLL, MPFROMSHORT( 0 ), MPFROM2SHORT( (SHORT)hard_line_of( a15 ), SB_SLIDERPOSITION ) );
    check( "WM_VSCROLL SB_SLIDERPOSITION: that line", SEND( MLM_QUERYFIRSTCHAR, 0, 0 ), a15 );
    WinSendMsg( mle, WM_VSCROLL, MPFROMSHORT( 0 ), MPFROM2SHORT( 0, SB_PAGEUP ) );
    check( "WM_VSCROLL SB_PAGEUP: above it", SEND( MLM_QUERYFIRSTCHAR, 0, 0 ) < a15, TRUE );

    WinSendMsg( mle, MLM_SETWRAP, MPFROMSHORT( TRUE ), 0 );
    wrapped_lines = SEND( MLM_QUERYLINECOUNT, 0, 0 );
    check( "word wrap: more lines than line breaks", wrapped_lines > lines, TRUE );
    row = SEND( MLM_LINEFROMCHAR, preamble, 0 );
    row_start = SEND( MLM_CHARFROMLINE, row + 1, 0 );
    check( "  a long paragraph goes on in the next line",
           row_start > preamble && row_start < preamble + hard_line_len( preamble ), TRUE );
    check( "  whose length has no line break", SEND( MLM_QUERYLINELENGTH, preamble, 0 ), row_start - preamble );
    WinSendMsg( mle, MLM_SETWRAP, MPFROMSHORT( FALSE ), 0 );
    check( "word wrap off: a line per line again", SEND( MLM_QUERYLINECOUNT, 0, 0 ), lines );

    /* Left at Article 1 for the script, the caret there too. */
    SEND( MLM_SETSEL, at_article1, at_article1 );
    SEND( MLM_SETFIRSTCHAR, at_article1, 0 );
    first_before = SEND( MLM_QUERYFIRSTCHAR, 0, 0 );
    check( "the view at Article 1", first_before, at_article1 );
    set_up = TRUE;
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_HSCROLL && set_up ) n_hscroll++;
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_VSCROLL ) {
            LONG first = SEND( MLM_QUERYFIRSTCHAR, 0, 0 );
            n_vscroll++;
            /* Those of the set-up's scrolls arrive with the view at Article 1. */
            if( set_up && first != first_before && n_seen < 16 ) seen[n_seen++] = first;
        }
        return 0;
    case WM_TIMER:
        if( ++ticks == 7 ) {
            check( "MLN_VSCROLL to the owner", n_vscroll > 0, TRUE );
            check( "the scroll bar's down arrow: a line down", n_seen > 0 ? seen[0] : -1,
                   SEND( MLM_CHARFROMLINE, SEND( MLM_LINEFROMCHAR, first_before, 0 ) + 1, 0 ) );
            check( "the wheel: further down", n_seen > 1 && seen[n_seen - 1] > seen[0], TRUE );
            check( "  the caret stayed", SEND( MLM_QUERYSEL, MLFQS_CURSORSEL, 0 ), at_article1 );
            check( "the wheel's tilt: sideways (MLN_HSCROLL)", n_hscroll > 0, TRUE );
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, ID_TIMER );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    HWND  frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    char  line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "MleScroll", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "MleScroll", "Universal Declaration of Human Rights",
                                0, NULLHANDLE, ID_MAIN, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 150, 460, 340, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    mle = WinCreateWindow( client, WC_MLE, "", WS_VISIBLE | MLS_BORDER | MLS_VSCROLL | MLS_HSCROLL,
                           8, 8, 440, 300, client, HWND_TOP, ID_MLE, NULL, NULL );
    check( "the MLE made", mle != NULLHANDLE, TRUE );
    text = load_text();
    if( text ) {
        WinSetWindowText( mle, text );
        join_line_breaks();
        line_checks();
    }
    WinSetFocus( HWND_DESKTOP, mle );
    WinStartTimer( hab, client, ID_TIMER, 1000 );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    p = append_str( line, "pm_mle_scroll_test: done " );
    p = append_long( p, n_passed );
    p = append_str( p, "/" );
    p = append_long( p, n_checks );
    append_str( p, "\r\n" );
    write_stdout( line );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
