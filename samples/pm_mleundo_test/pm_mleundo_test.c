/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_mleundo_test.c - an MLE's undo history (ADR-0174: Warpine's own
 * MLM_WRPSETUNDOLEVELS, MLM_WRPREDO, MLM_WRPQUERYREDO,
 * MLM_WRPQUERYUNDOLEVELS) next to OS/2's single undo
 *
 * Two MLEs in a frame, changed by MLM_INSERT at the end of their text:
 *   one left at OS/2's single level: MLM_UNDO undoes the last change and a
 *   second MLM_UNDO redoes it; MLM_WRPREDO does nothing;
 *   one with three levels: MLM_UNDO steps back one change at a time, as
 *   far as three, MLM_WRPREDO steps forward again, a new change ends what
 *   could be redone, and MLM_RESETUNDO forgets both.
 * No input is needed; the program ends by itself.
 *
 * Each check is written to stdout:
 *
 *   pm_mleundo_test: <name>: ok
 *   pm_mleundo_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_mleundo_test: done <passed>/<total>".
 */
#define INCL_WIN
#include <os2.h>
#include <string.h>

/* Warpine's own MLE messages (<os2/warpine.h> in Warpine's SDK). */
#define MLM_WRPSETUNDOLEVELS   0x0FB2
#define MLM_WRPQUERYUNDOLEVELS 0x0FB3
#define MLM_WRPREDO            0x0FB4
#define MLM_WRPQUERYREDO       0x0FB5

static int n_checks = 0;
static int n_passed = 0;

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
    char *p = append_str( append_str( line, "pm_mleundo_test: " ), what );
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

/* `text` appended to MLE `mle`'s text: one change. */
static void append( HWND mle, PSZ text )
{
    LONG len = (LONG)WinSendMsg( mle, MLM_QUERYTEXTLENGTH, 0, 0 );
    WinSendMsg( mle, MLM_SETSEL, MPFROMLONG( len ), MPFROMLONG( len ) );
    WinSendMsg( mle, MLM_INSERT, MPFROMP( text ), 0 );
}

/* Whether MLE `mle`'s text is `want`. */
static LONG text_is( HWND mle, const char *want )
{
    char buf[64];
    WinQueryWindowText( mle, sizeof( buf ), buf );
    return strcmp( buf, want ) == 0;
}

static void single_level( HWND mle )
{
    check( "one level by default", (LONG)WinSendMsg( mle, MLM_WRPQUERYUNDOLEVELS, 0, 0 ), 1 );
    append( mle, "a" );
    append( mle, "b" );
    check( "OS/2: MLM_UNDO undoes the last change", (LONG)WinSendMsg( mle, MLM_UNDO, 0, 0 ) && text_is( mle, "a" ), TRUE );
    check( "... MLM_WRPREDO does nothing", (LONG)WinSendMsg( mle, MLM_WRPREDO, 0, 0 ), FALSE );
    check( "... a second MLM_UNDO redoes it", (LONG)WinSendMsg( mle, MLM_UNDO, 0, 0 ) && text_is( mle, "ab" ), TRUE );
}

static void three_levels( HWND mle )
{
    check( "MLM_WRPSETUNDOLEVELS returns the levels before", (LONG)WinSendMsg( mle, MLM_WRPSETUNDOLEVELS, MPFROMLONG( 3 ), 0 ), 1 );
    check( "... MLM_WRPQUERYUNDOLEVELS", (LONG)WinSendMsg( mle, MLM_WRPQUERYUNDOLEVELS, 0, 0 ), 3 );
    append( mle, "1" );
    append( mle, "2" );
    append( mle, "3" );
    append( mle, "4" );
    WinSendMsg( mle, MLM_UNDO, 0, 0 );
    check( "MLM_UNDO steps back a change", text_is( mle, "123" ), TRUE );
    check( "... and again, not redoing", (LONG)WinSendMsg( mle, MLM_UNDO, 0, 0 ) && text_is( mle, "12" ), TRUE );
    check( "... a third time", (LONG)WinSendMsg( mle, MLM_UNDO, 0, 0 ) && text_is( mle, "1" ), TRUE );
    check( "... not past the three levels", (LONG)WinSendMsg( mle, MLM_UNDO, 0, 0 ), FALSE );
    check( "MLM_WRPQUERYREDO after undoing", (LONG)WinSendMsg( mle, MLM_WRPQUERYREDO, 0, 0 ), TRUE );
    check( "MLM_WRPREDO steps forward", (LONG)WinSendMsg( mle, MLM_WRPREDO, 0, 0 ) && text_is( mle, "12" ), TRUE );
    check( "... and again", (LONG)WinSendMsg( mle, MLM_WRPREDO, 0, 0 ) && text_is( mle, "123" ), TRUE );
    append( mle, "X" );
    check( "a new change ends redo", (LONG)WinSendMsg( mle, MLM_WRPQUERYREDO, 0, 0 ), FALSE );
    check( "... MLM_WRPREDO does nothing", (LONG)WinSendMsg( mle, MLM_WRPREDO, 0, 0 ) || !text_is( mle, "123X" ), FALSE );
    WinSendMsg( mle, MLM_RESETUNDO, 0, 0 );
    check( "MLM_RESETUNDO forgets the history", (LONG)WinSendMsg( mle, MLM_QUERYUNDO, 0, 0 ), FALSE );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SIZEBORDER;
    HWND  client, frame, one, three;
    char  line[48];

    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, WC_STATIC, "MLE undo", WS_VISIBLE | SS_TEXT,
                                NULLHANDLE, 0, &client );
    one = WinCreateWindow( frame, WC_MLE, "", WS_VISIBLE, 10, 10, 150, 60, frame, HWND_TOP, 1, NULL, NULL );
    three = WinCreateWindow( frame, WC_MLE, "", WS_VISIBLE, 170, 10, 150, 60, frame, HWND_TOP, 2, NULL, NULL );
    single_level( one );
    three_levels( three );
    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_mleundo_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
