/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_ctls_test.c - what the messages of the simple controls answer
 * (ADR-0249), as their pages in the PM Reference say:
 *
 *   - buttons: states, highlighting, autosizing;
 *   - entry fields: selection, limit and its EN_OVERFLOW, which the owner
 *     may answer by making room; read-only binds the user only;
 *   - list boxes: where an item goes, the order of the sorted ones,
 *     searching, many items at once, several selections;
 *   - combination boxes, multiple-line entry fields, spin buttons and
 *     scroll bars.
 *
 * Each check is written to stdout as "pm_ctls_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_ctls_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

enum { ID_BUTTON = 10, ID_FIELD, ID_LIST, ID_MULTI, ID_COMBO, ID_MLE, ID_SPIN, ID_BAR };

/* An address no program has. */
#define NOWHERE ( (PVOID)0xF0000000 )

static HWND client;
static int  n_checks, n_passed;

/* What the owner does as a field or an MLE overflows: nothing, or make
 * room for so many more and have it tried again. */
static LONG room;
static LONG overflows, over_by;
/* What the spin button told: the codes, each a bit. */
static LONG spin_told;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_ctls_test: %s: ok\n", name );
    } else {
        printf( "pm_ctls_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

static LONG ask( HWND hwnd, ULONG msg, LONG mp1, LONG mp2 )
{
    return( LONGFROMMR( WinSendMsg( hwnd, msg, MPFROMLONG( mp1 ), MPFROMLONG( mp2 ) ) ) );
}

static LONG give( HWND hwnd, ULONG msg, LONG mp1, const void *p )
{
    return( LONGFROMMR( WinSendMsg( hwnd, msg, MPFROMLONG( mp1 ), MPFROMP( p ) ) ) );
}

static LONG insert( HWND hwnd, const char *text )
{
    return( LONGFROMMR( WinSendMsg( hwnd, MLM_INSERT, MPFROMP( text ), 0 ) ) );
}

static LONG text_is( HWND hwnd, const char *want )
{
    char text[80];

    WinQueryWindowText( hwnd, sizeof( text ), (PSZ)text );
    return( strcmp( text, want ) == 0 );
}

static void key( HWND hwnd, char c )
{
    WinSendMsg( hwnd, WM_CHAR, MPFROMSH2CH( KC_CHAR, 1, 0 ), MPFROM2SHORT( c, 0 ) );
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    USHORT id = SHORT1FROMMP( mp1 ), code = SHORT2FROMMP( mp1 );
    HWND   from;
    HPS    hps;
    RECTL  rcl;

    switch( msg ) {
    case WM_CONTROL:
        from = WinWindowFromID( hwnd, id );
        if( id == ID_FIELD && code == EN_OVERFLOW ) {
            overflows++;
            over_by = ask( from, EM_QUERYSEL, 0, 0 );
            if( room > 0 ) ask( from, EM_SETTEXTLIMIT, room, 0 );
            return( MRFROMLONG( room > 0 ) );
        }
        if( id == ID_MLE && code == MLN_TEXTOVERFLOW ) {
            overflows++;
            over_by = LONGFROMMP( mp2 );
            if( room > 0 ) ask( from, MLM_SETTEXTLIMIT, room, 0 );
            return( MRFROMLONG( room > 0 ) );
        }
        if( id == ID_SPIN ) spin_told |= 1L << ( code & 31 );
        return( 0 );
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

static HWND make( int id, PCSZ class, const char *text, ULONG style, LONG x, LONG y, LONG cx, LONG cy )
{
    return( WinCreateWindow( client, (PSZ)class, (PSZ)text, style | WS_VISIBLE, x, y, cx, cy, client, HWND_TOP,
                             (ULONG)id, NULL, NULL ) );
}

static void buttons( void )
{
    HWND  hwnd = make( ID_BUTTON, WC_BUTTON, "~Three", BS_AUTO3STATE, 10, 200, 100, 24 );
    HWND  sized;
    RECTL wide, narrow;

    ask( hwnd, BM_CLICK, TRUE, 0 );
    ask( hwnd, BM_CLICK, TRUE, 0 );
    equal( "a three-state button after two clicks", ask( hwnd, BM_QUERYCHECK, 0, 0 ), 2 );
    equal( "BM_SETCHECK answers the state before", ask( hwnd, BM_SETCHECK, 1, 0 ), 2 );
    equal( "BM_SETHILITE too", ask( hwnd, BM_SETHILITE, TRUE, 0 ), FALSE );
    equal( "  and again", ask( hwnd, BM_SETHILITE, FALSE, 0 ), TRUE );
    WinDestroyWindow( hwnd );

    sized = make( ID_BUTTON, WC_BUTTON, "A longer text", BS_PUSHBUTTON | BS_AUTOSIZE, 10, 200, -1, -1 );
    WinQueryWindowRect( sized, &wide );
    WinDestroyWindow( sized );
    sized = make( ID_BUTTON, WC_BUTTON, "A", BS_PUSHBUTTON | BS_AUTOSIZE, 10, 200, -1, -1 );
    WinQueryWindowRect( sized, &narrow );
    equal( "BS_AUTOSIZE follows the text", wide.xRight > narrow.xRight && narrow.xRight > 0 && narrow.yTop > 0, TRUE );
    WinDestroyWindow( sized );
}

static void fields( void )
{
    HWND hwnd = make( ID_FIELD, WC_ENTRYFIELD, "", ES_MARGIN, 10, 170, 120, 20 );

    WinSetWindowText( hwnd, (PSZ)"one two" );
    equal( "EM_QUERYCHANGED", ask( hwnd, EM_QUERYCHANGED, 0, 0 ), TRUE );
    equal( "  since the last time asked", ask( hwnd, EM_QUERYCHANGED, 0, 0 ), FALSE );
    equal( "EM_SETSEL", ask( hwnd, EM_SETSEL, MAKELONG( 4, 99 ), 0 ), TRUE );
    equal( "EM_QUERYSEL: to the end of the text", ask( hwnd, EM_QUERYSEL, 0, 0 ), MAKELONG( 4, 7 ) );
    equal( "EM_COPY", ask( hwnd, EM_COPY, 0, 0 ), TRUE );
    ask( hwnd, EM_SETREADONLY, TRUE, 0 );
    key( hwnd, 'x' );
    equal( "a read-only field refuses its user", text_is( hwnd, "one two" ), TRUE );
    equal( "and not the program", ask( hwnd, EM_CLEAR, 0, 0 ) && text_is( hwnd, "one " ), TRUE );
    ask( hwnd, EM_SETREADONLY, FALSE, 0 );
    equal( "EM_PASTE", ask( hwnd, EM_PASTE, 0, 0 ) && text_is( hwnd, "one two" ), TRUE );

    ask( hwnd, EM_SETTEXTLIMIT, 7, 0 );
    key( hwnd, 'x' );
    equal( "a key past the limit is told once", overflows, 1 );
    equal( "and changes nothing", text_is( hwnd, "one two" ), TRUE );
    room = 10;
    key( hwnd, 'x' );
    equal( "an owner that makes room has it", text_is( hwnd, "one twox" ), TRUE );
    room = 0;
    WinDestroyWindow( hwnd );
}

static void lists( void )
{
    static const char *const words[] = { "pear", "Apple", "fig", "apple" };
    static PCSZ more[] = { (PCSZ)"x", (PCSZ)"w" };
    HWND     hwnd = make( ID_LIST, WC_LISTBOX, "", 0, 10, 80, 120, 80 );
    HWND     multi = make( ID_MULTI, WC_LISTBOX, "", LS_MULTIPLESEL, 140, 80, 120, 80 );
    LBOXINFO info;
    char     text[16];
    int      i;

    for( i = 0; i < 4; i++ ) give( hwnd, LM_INSERTITEM, LIT_SORTASCENDING, words[i] );
    give( hwnd, LM_QUERYITEMTEXT, MAKELONG( 2, sizeof( text ) ), text );
    equal( "sorted without regard to case", strcmp( text, "fig" ), 0 );
    equal( "an item past the end is refused", give( hwnd, LM_INSERTITEM, 9, "no" ), LIT_ERROR );
    equal( "one whose text cannot be read", give( hwnd, LM_INSERTITEM, 0, NOWHERE ), LIT_ERROR );
    equal( "the count", ask( hwnd, LM_QUERYITEMCOUNT, 0, 0 ), 4 );
    equal( "LM_SEARCHSTRING LSS_PREFIX",
           give( hwnd, LM_SEARCHSTRING, MAKELONG( LSS_PREFIX, LIT_FIRST ), "PE" ), 3 );
    equal( "  with the case", give( hwnd, LM_SEARCHSTRING, MAKELONG( LSS_PREFIX | LSS_CASESENSITIVE, LIT_FIRST ), "PE" ),
           LIT_NONE );
    memset( &info, 0, sizeof( info ) );
    info.lItemIndex = LIT_END;
    info.ulItemCount = 2;
    equal( "LM_INSERTMULTITEMS",
           LONGFROMMR( WinSendMsg( hwnd, LM_INSERTMULTITEMS, MPFROMP( &info ), MPFROMP( more ) ) ), 2 );
    equal( "deselecting what is not selected", ask( hwnd, LM_SELECTITEM, 1, FALSE ), FALSE );
    equal( "selecting", ask( hwnd, LM_SELECTITEM, 1, TRUE ), TRUE );
    equal( "a list of one selection ignores the start", ask( hwnd, LM_QUERYSELECTION, 3, 0 ), 1 );
    equal( "LM_DELETEITEM: how many are left", ask( hwnd, LM_DELETEITEM, 1, 0 ), 5 );
    equal( "its selection is gone", ask( hwnd, LM_QUERYSELECTION, LIT_FIRST, 0 ), LIT_NONE );

    for( i = 0; i < 4; i++ ) give( multi, LM_INSERTITEM, LIT_END, words[i] );
    ask( multi, LM_SELECTITEM, 1, TRUE );
    ask( multi, LM_SELECTITEM, 3, TRUE );
    equal( "several selections: the first", ask( multi, LM_QUERYSELECTION, LIT_FIRST, 0 ), 1 );
    equal( "  the one after it", ask( multi, LM_QUERYSELECTION, 1, 0 ), 3 );
    WinDestroyWindow( hwnd );
    WinDestroyWindow( multi );
}

static void combos( void )
{
    HWND hwnd = make( ID_COMBO, WC_COMBOBOX, "", CBS_DROPDOWN, 270, 80, 120, 110 );

    give( hwnd, LM_INSERTITEM, LIT_END, "Alpha" );
    give( hwnd, LM_INSERTITEM, LIT_END, "Beta" );
    ask( hwnd, LM_SELECTITEM, 1, TRUE );
    equal( "a combination box shows its selection", text_is( hwnd, "Beta" ), TRUE );
    equal( "its list is not shown for it", ask( hwnd, CBM_ISLISTSHOWING, 0, 0 ), FALSE );
    equal( "CBM_SHOWLIST", ask( hwnd, CBM_SHOWLIST, TRUE, 0 ) && ask( hwnd, CBM_ISLISTSHOWING, 0, 0 ), TRUE );
    ask( hwnd, CBM_SHOWLIST, FALSE, 0 );
    give( hwnd, LM_SETITEMTEXT, 1, "Gamma" );
    equal( "the field follows the item's new text", text_is( hwnd, "Gamma" ), TRUE );
    WinSetWindowText( hwnd, (PSZ)"" );
    key( WinWindowFromID( hwnd, CBID_EDIT ), 'a' );
    equal( "a typed letter is completed from the list", text_is( hwnd, "alpha" ), TRUE );
    WinDestroyWindow( hwnd );
}

static void mles( void )
{
    HWND        hwnd = make( ID_MLE, WC_MLE, "", 0, 10, 10, 200, 60 );
    HWND        set;
    MLECTLDATA  data;

    equal( "MLM_INSERT", insert( hwnd, "one two" ), 7 );
    equal( "MLM_SETSEL with a point below 0", ask( hwnd, MLM_SETSEL, 4, 7 ) && ask( hwnd, MLM_SETSEL, -1, 5 ), TRUE );
    equal( "  leaves that one", ask( hwnd, MLM_QUERYSEL, MLFQS_MINMAXSEL, 0 ), MAKELONG( 4, 5 ) );
    ask( hwnd, MLM_SETREADONLY, TRUE, 0 );
    key( hwnd, 'x' );
    equal( "a read-only MLE refuses its user", text_is( hwnd, "one two" ), TRUE );
    equal( "MLM_CUT: the bytes, also of a read-only one", ask( hwnd, MLM_CUT, 0, 0 ), 1 );
    equal( "MLM_PASTE", ask( hwnd, MLM_PASTE, 0, 0 ), 1 );
    equal( "  puts it back", text_is( hwnd, "one two" ), TRUE );
    ask( hwnd, MLM_SETREADONLY, FALSE, 0 );
    equal( "MLM_SETTEXTLIMIT below the text: by how much", ask( hwnd, MLM_SETTEXTLIMIT, 5, 0 ), 2 );
    equal( "MLM_FORMAT: the format before", ask( hwnd, MLM_FORMAT, MLFIE_NOTRANS, 0 ), MLFIE_CFTEXT );
    equal( "MLM_SETTABSTOP 0 is refused", ask( hwnd, MLM_SETTABSTOP, 0, 0 ) < 0, TRUE );
    overflows = 0;
    ask( hwnd, MLM_SETTEXTLIMIT, 7, 0 );
    room = 20;
    key( hwnd, '!' );
    equal( "MLN_TEXTOVERFLOW: by one", overflows * 10 + over_by, 11 );
    equal( "an owner that makes room has it", ask( hwnd, MLM_QUERYTEXTLENGTH, 0, 0 ), 8 );
    room = 0;
    WinDestroyWindow( hwnd );

    memset( &data, 0, sizeof( data ) );
    data.cbCtlData = sizeof( data );
    data.afIEFormat = MLFIE_NOTRANS;
    data.cchText = 30;
    data.iptAnchor = 1;
    data.iptCursor = 3;
    set = WinCreateWindow( client, WC_MLE, (PSZ)"text", MLS_DISABLEUNDO, 10, 10, 200, 60, client, HWND_TOP, ID_MLE,
                           &data, NULL );
    equal( "MLECTLDATA: the limit", ask( set, MLM_QUERYTEXTLIMIT, 0, 0 ), 30 );
    equal( "  the selection", ask( set, MLM_QUERYSEL, MLFQS_MINMAXSEL, 0 ), MAKELONG( 1, 3 ) );
    insert( set, "a" );
    equal( "MLS_DISABLEUNDO", ask( set, MLM_QUERYUNDO, 0, 0 ), 0 );
    WinDestroyWindow( set );
}

static void spins( void )
{
    HWND hwnd = make( ID_SPIN, WC_SPINBUTTON, "", SPBS_MASTER | SPBS_NUMERICONLY, 270, 10, 90, 24 );
    LONG value = -1, high = -1, low = -1;

    ask( hwnd, SPBM_SETLIMITS, 100, 10 );
    equal( "SPBM_QUERYLIMITS",
           LONGFROMMR( WinSendMsg( hwnd, SPBM_QUERYLIMITS, MPFROMP( &high ), MPFROMP( &low ) ) ) && high == 100 && low == 10,
           TRUE );
    equal( "limits the wrong way round are refused", ask( hwnd, SPBM_SETLIMITS, 1, 5 ), FALSE );
    equal( "SPBM_SETCURRENTVALUE past the limit", ask( hwnd, SPBM_SETCURRENTVALUE, 200, 0 ), FALSE );
    WinSetWindowText( hwnd, (PSZ)"50" );
    ask( hwnd, SPBM_SPINUP, 1, 0 );
    equal( "it spins from what was typed", text_is( hwnd, "51" ), TRUE );
    ask( hwnd, SPBM_SPINDOWN, 45, 0 );
    WinSendMsg( hwnd, SPBM_QUERYVALUE, MPFROMP( &value ), MPFROM2SHORT( 0, SPBQ_DONOTUPDATE ) );
    equal( "and round the end", value, 97 );
    ask( hwnd, SPBM_OVERRIDESETLIMITS, 50, 10 );
    equal( "SPBM_OVERRIDESETLIMITS leaves the value", text_is( hwnd, "97" ), TRUE );
    spin_told = 0;
    WinSetFocus( HWND_DESKTOP, hwnd );
    equal( "SPBN_SETFOCUS", spin_told, 1L << ( SPBN_SETFOCUS & 31 ) );
    spin_told = 0;
    WinSetFocus( HWND_DESKTOP, client );
    equal( "SPBN_KILLFOCUS", spin_told, 1L << ( SPBN_KILLFOCUS & 31 ) );
    WinDestroyWindow( hwnd );
}

static void bars( void )
{
    HWND  hwnd = make( ID_BAR, WC_SCROLLBAR, "", SBS_VERT, 400, 10, 16, 150 );
    LONG  arrow = WinQuerySysValue( HWND_DESKTOP, SV_CYVSCROLLARROW );

    ask( hwnd, SBM_SETSCROLLBAR, 5, MAKELONG( 2, 20 ) );
    equal( "SBM_QUERYPOS", ask( hwnd, SBM_QUERYPOS, 0, 0 ), 5 );
    equal( "SBM_QUERYRANGE", ask( hwnd, SBM_QUERYRANGE, 0, 0 ), MAKELONG( 2, 20 ) );
    ask( hwnd, SBM_SETPOS, 99, 0 );
    equal( "a position past the range is its end", ask( hwnd, SBM_QUERYPOS, 0, 0 ), 20 );
    equal( "an arrow has a height", arrow > 0 && arrow < 75, TRUE );
    WinDestroyWindow( hwnd );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_SHELLPOSITION;
    HWND  frame;

    WinRegisterClass( hab, (PSZ)"Ctls", client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)"Ctls", (PSZ)"What controls answer", 0, NULLHANDLE,
                                1, &client );
    buttons();
    fields();
    lists();
    combos();
    mles();
    spins();
    bars();
    printf( "pm_ctls_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
