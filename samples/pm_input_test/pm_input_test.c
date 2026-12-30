/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_input_test.c - what a window is told of the pointing device and the
 * keyboard (ADR-0249).
 *
 *   - Clicks, motions and chords (WM_BUTTONnCLICK, WM_BUTTONnMOTIONSTART and
 *     -END, WM_CHORD), and what is asked for with them (WM_SINGLESELECT,
 *     WM_OPEN, WM_TEXTEDIT, WM_BEGINSELECT, WM_ENDSELECT, WM_BEGINDRAG,
 *     WM_ENDDRAG, WM_CONTEXTMENU), by the mouse and by the keyboard.
 *   - The system values that say which asks for what, read and set.
 *   - One WM_CHAR for a key and its character.
 *   - What a window leaves to WinDefWindowProc goes to its owner.
 *
 * A script (tests/integration.rs) plays the input and presses F5 after each
 * group: what the client was told since the last F5 is then compared. The
 * messages are written down as words: d1 u1 D1 c1 for button 1 down, up,
 * double and clicked, (1 and )1 for its motion's start and end.
 *
 * Each check is written to stdout:
 *
 *   pm_input_test: <name>: ok
 *   pm_input_test: <name>: FAIL got <what was told> want <what is right>
 *
 * followed by "pm_input_test: done <passed>/<total>".
 */
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define TOLD_LENGTH  512
#define TIMER_ID     1
#define TIMER2_ID    2
#define TIME_LIMIT   25000          /* ms: a stuck run ends */
#define VK_CHECK     VK_F5
#define KEYS_HELD    ( KC_SHIFT | KC_CTRL | KC_ALT )

static HAB   hab;
static HWND  frame, client, child;
static char  told[TOLD_LENGTH];
static int   n_checks, n_passed, group;
static POINTS down_at;              /* where button 1 or 2 went down last */
static BOOL  finished;

static void check( const char *name, const char *want )
{
    n_checks++;
    if( strcmp( told, want ) == 0 ) {
        n_passed++;
        printf( "pm_input_test: %s: ok\n", name );
    } else {
        printf( "pm_input_test: %s: FAIL got %s want %s\n", name, told, want );
    }
    fflush( stdout );
    told[0] = '\0';
}

static void check_that( const char *name, BOOL ok )
{
    char save[TOLD_LENGTH];
    strcpy( save, told );
    strcpy( told, ok ? "yes" : "no" );
    check( name, "yes" );
    strcpy( told, save );
}

static void note( const char *what )
{
    if( strlen( told ) + strlen( what ) + 2 > sizeof told ) return;
    if( told[0] != '\0' ) strcat( told, " " );
    strcat( told, what );
}

static LONG value( LONG index ) { return WinQuerySysValue( HWND_DESKTOP, index ); }

/* A message asked for: "?" after it when its point or fPointer is wrong. */
static void asked( const char *what, BOOL right )
{
    char word[16];
    sprintf( word, "%s%s", what, right ? "" : "?" );
    note( word );
}

static BOOL here( MPARAM point ) { return SHORT1FROMMP( point ) == (USHORT)down_at.x && SHORT2FROMMP( point ) == (USHORT)down_at.y; }

/* Set the values for the next group of input, or end. */
static void next_group( void )
{
    ULONG ulOwn;

    switch( group++ ) {
    case 0: check( "a click", "d1 u1 c1 SELECT" ); break;
    case 1: check( "a double click", "d1 u1 c1 SELECT D1 OPEN u1" ); break;
    case 2: check( "button 2 clicked", "d2 u2 MENU c2" ); break;
    case 3: check( "a motion with button 1", "d1 (1 BEGIN u1 )1 END" ); break;
    case 4: check( "a motion with button 2", "d2 (2 DRAG u2 )2 DROP" ); break;
    case 5: check( "buttons 1 and 2 together", "d1 d2 CHORD u2 u1" ); break;
    case 6: check( "Alt and a click", "d1 u1 c1/20 EDIT" );
        ulOwn = WM_BUTTON1CLICK | ( (ULONG)KC_CTRL << 16 );
        check_that( "WinSetSysValue SV_SINGLESELECT", WinSetSysValue( HWND_DESKTOP, SV_SINGLESELECT, (LONG)ulOwn )
                    && value( SV_SINGLESELECT ) == (LONG)ulOwn );
        check_that( "WinSetSysValue SV_CXMOTIONSTART", WinSetSysValue( HWND_DESKTOP, SV_CXMOTIONSTART, 60 ) );
        WinSetSysValue( HWND_DESKTOP, SV_CYMOTIONSTART, 60 );
        break;
    case 7: check( "a click that no longer selects", "d1 u1 c1" ); break;
    case 8: check( "Ctrl and a click does", "d1 u1 c1/10 SELECT" ); break;
    case 9: check( "too short for a motion", "d1 u1 c1" );
        WinSetSysValue( HWND_DESKTOP, SV_SINGLESELECT, WM_BUTTON1CLICK );
        WinSetSysValue( HWND_DESKTOP, SV_OPENKB, VK_F9 | ( (LONG)KC_SHIFT << 16 ) );
        break;
    case 10: check( "a window that leaves all to the default", "u1 c1 SELECT u2 MENU c2" ); break;
    case 11: check( "Shift+F10, and SV_OPENKB's key", "menu ^v41/lone open ^v40/lone" ); break;
    case 12: check( "a key and its character", "a v0 +char ^a/lone B v0 +char ^B/lone" ); break;
    case 13: check( "keys without a character", "v37 ^v37/lone" ); break;
    case 14: check( "the space bar", "x v0 +char ^x/lone   v16 +char ^ /lone y v0 +char ^y/lone" ); break;
    case 15: check( "button 3", "d3 (3 u3 )3 d3 u3 c3 D3 u3" ); finished = TRUE; break;
    }
}

/* A key: its character and virtual key, "+char" with KC_CHAR; "^" and the
 * character it had for a release. */
static void key( MPARAM mp1, MPARAM mp2 )
{
    USHORT fs = SHORT1FROMMP( mp1 );
    USHORT ch = SHORT1FROMMP( mp2 ), vk = SHORT2FROMMP( mp2 );
    char   word[32];

    if( !( fs & KC_VIRTUALKEY ) ) vk = 0;
    if( vk == VK_SHIFT || vk == VK_CTRL || vk == VK_ALT ) return;
    if( vk == VK_CHECK ) {
        if( !( fs & KC_KEYUP ) ) next_group();
        return;
    }
    if( CHAR4FROMMP( mp1 ) == 0 ) note( "(no scan code)" );
    if( fs & KC_KEYUP ) {
        if( fs & KC_CHAR ) note( "(KC_CHAR)" );
        if( ch != 0 ) sprintf( word, "^%c%s", ch, fs & KC_LONEKEY ? "/lone" : "" );
        else sprintf( word, "^v%d%s", vk, fs & KC_LONEKEY ? "/lone" : "" );
        note( word );
        return;
    }
    if( ch != 0 ) { sprintf( word, "%c", ch ); note( word ); }
    sprintf( word, "v%d", vk );
    note( word );
    if( fs & KC_CHAR ) note( "+char" );
}

/* Buttons and motions; the keys held with a click. */
static BOOL button( ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    static const struct { ULONG msg; const char *word; } words[] = {
        { WM_BUTTON1DOWN, "d1" }, { WM_BUTTON1UP, "u1" }, { WM_BUTTON1DBLCLK, "D1" }, { WM_BUTTON1CLICK, "c1" },
        { WM_BUTTON2DOWN, "d2" }, { WM_BUTTON2UP, "u2" }, { WM_BUTTON2DBLCLK, "D2" }, { WM_BUTTON2CLICK, "c2" },
        { WM_BUTTON1MOTIONSTART, "(1" }, { WM_BUTTON1MOTIONEND, ")1" },
        { WM_BUTTON2MOTIONSTART, "(2" }, { WM_BUTTON2MOTIONEND, ")2" }, { WM_CHORD, "CHORD" },
        { WM_BUTTON3DOWN, "d3" }, { WM_BUTTON3UP, "u3" }, { WM_BUTTON3DBLCLK, "D3" }, { WM_BUTTON3CLICK, "c3" },
        { WM_BUTTON3MOTIONSTART, "(3" }, { WM_BUTTON3MOTIONEND, ")3" },
    };
    char   word[24];
    size_t i;

    for( i = 0; i < sizeof words / sizeof words[0] && words[i].msg != msg; i++ ) ;
    if( i == sizeof words / sizeof words[0] ) return FALSE;
    strcpy( word, words[i].word );
    if( msg == WM_BUTTON1DOWN || msg == WM_BUTTON2DOWN ) {
        down_at.x = (SHORT)SHORT1FROMMP( mp1 );
        down_at.y = (SHORT)SHORT2FROMMP( mp1 );
    }
    /* A motion starts where the button was pressed. */
    if( ( msg == WM_BUTTON1MOTIONSTART || msg == WM_BUTTON2MOTIONSTART ) && !here( mp1 ) ) strcat( word, "?" );
    if( ( msg == WM_BUTTON1CLICK || msg == WM_BUTTON2CLICK ) && ( SHORT2FROMMP( mp2 ) & KEYS_HELD ) )
        sprintf( word + strlen( word ), "/%x", SHORT2FROMMP( mp2 ) & KEYS_HELD );
    note( word );
    return TRUE;
}

static MRESULT EXPENTRY WndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( hwnd == child && msg != WM_ERASEBACKGROUND ) return WinDefWindowProc( hwnd, msg, mp1, mp2 );
    if( button( msg, mp1, mp2 ) ) return MRFROMSHORT( TRUE );
    switch( msg ) {
    case WM_CHAR:
        key( mp1, mp2 );
        return MRFROMSHORT( TRUE );
    /* The point, then whether by the pointer. */
    case WM_SINGLESELECT: asked( "SELECT", SHORT1FROMMP( mp2 ) == TRUE ); return MRFROMSHORT( TRUE );
    case WM_BEGINSELECT:  asked( "BEGIN", here( mp1 ) && SHORT1FROMMP( mp2 ) == TRUE ); return MRFROMSHORT( TRUE );
    case WM_ENDSELECT:    asked( "END", !here( mp1 ) && SHORT1FROMMP( mp2 ) == TRUE ); return MRFROMSHORT( TRUE );
    case WM_BEGINDRAG:    asked( "DRAG", here( mp1 ) && SHORT1FROMMP( mp2 ) == TRUE ); return MRFROMSHORT( TRUE );
    case WM_ENDDRAG:      asked( "DROP", !here( mp1 ) && SHORT1FROMMP( mp2 ) == TRUE ); return MRFROMSHORT( TRUE );
    /* The other way round. */
    case WM_OPEN:
        if( SHORT1FROMMP( mp1 ) ) asked( "OPEN", here( mp2 ) );
        else asked( "open", LONGFROMMP( mp2 ) == 0 );
        return MRFROMSHORT( TRUE );
    case WM_TEXTEDIT:     asked( "EDIT", SHORT1FROMMP( mp1 ) == TRUE && here( mp2 ) ); return MRFROMSHORT( TRUE );
    /* fPointer in the high word, TRUE for the keyboard. */
    case WM_CONTEXTMENU:
        if( SHORT2FROMMP( mp2 ) ) asked( "menu", LONGFROMMP( mp1 ) == 0 );
        else note( "MENU" );
        return MRFROMSHORT( TRUE );
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) == TIMER_ID ) finished = TRUE;
        return 0;
    case WM_ERASEBACKGROUND:
        return MRFROMSHORT( TRUE );
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static void values( void )
{
    LONG timers = value( SV_CTIMERS );
    check_that( "the mouse messages' values",
                value( SV_SINGLESELECT ) == WM_BUTTON1CLICK && value( SV_OPEN ) == WM_BUTTON1DBLCLK
                && value( SV_BEGINDRAG ) == WM_BUTTON2MOTIONSTART && value( SV_ENDDRAG ) == WM_BUTTON2MOTIONEND );
    check_that( "limits that are none are 0 no longer",
                value( SV_CXMOTIONSTART ) > 0 && value( SV_CYMOTIONSTART ) > 0 && value( SV_CHORDTIME ) > 0
                && value( SV_CXCHORD ) > 0 && value( SV_CYVSCROLLARROW ) > 0 && value( SV_CXMINMAXBUTTON ) > 0 );
    check_that( "WinSetSysValue of a size of the screen fails", !WinSetSysValue( HWND_DESKTOP, SV_CXSCREEN, 640 )
                && value( SV_CXSCREEN ) != 640 );
    WinStartTimer( hab, client, TIMER2_ID, TIME_LIMIT );
    check_that( "SV_CTIMERS counts the timers left", timers > 0 && value( SV_CTIMERS ) == timers - 1 );
    WinStopTimer( hab, client, TIMER2_ID );
    WinCreateCursor( client, 0, 0, 2, 10, CURSOR_SOLID, NULL );
    check_that( "SV_CURSORLEVEL of a hidden cursor", value( SV_CURSORLEVEL ) == 1 );
    WinShowCursor( client, TRUE );
    check_that( "SV_CURSORLEVEL of a shown one", value( SV_CURSORLEVEL ) == 0 );
    WinDestroyCursor( client );
}

int main( void )
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    HMQ   hmq;
    QMSG  qmsg;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PCSZ)"InputTest", WndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PCSZ)"InputTest", (PCSZ)"Input", 0, NULLHANDLE, 1, &client );
    child = WinCreateWindow( client, (PCSZ)"InputTest", (PCSZ)"", WS_VISIBLE, 250, 50, 100, 100, client, HWND_TOP, 10, NULL, NULL );
    WinSetWindowPos( frame, HWND_TOP, 40, 100, 400, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE );
    WinSetFocus( HWND_DESKTOP, client );
    values();
    told[0] = '\0';
    WinStartTimer( hab, client, TIMER_ID, TIME_LIMIT );
    while( !finished && WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinStopTimer( hab, client, TIMER_ID );
    check_that( "every group was played", group == 16 );
    printf( "pm_input_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return n_passed == n_checks ? 0 : 1;
}
