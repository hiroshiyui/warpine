/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_create_test.c - WM_CREATE's CREATESTRUCT, and a window refusing its
 * creation (round twelve P1)
 *
 * The PM Reference's WM_CREATE: mp1 is the control data, mp2 a
 * CREATESTRUCT holding what the window was created with; a window
 * procedure answering TRUE has the window discarded and its creation
 * fail. The program checks:
 *
 *   - WinCreateWindow: every CREATESTRUCT field is what the call gave;
 *   - WinCreateStdWindow: the client's CREATESTRUCT names the frame as its
 *     parent and owner, FID_CLIENT as its id; a client that answers TRUE
 *     fails the call (NULLHANDLE, *phwndClient NULLHANDLE) and the frame
 *     is gone;
 *   - a dialog template's items of the program's classes get WM_CREATE
 *     before WM_INITDLG, their control data in mp1 and the CREATESTRUCT
 *     pointing into the template; the item answering TRUE is left out of
 *     the dialog.
 *
 * Each check is written to stdout:
 *
 *   pm_create_test: <name>: ok
 *   pm_create_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_create_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOSRESOURCES
#include <os2.h>
#include <string.h>
#include "pm_create_test.h"

#define ID_MADE 77

static int n_checks = 0;
static int n_passed = 0;

/* What each window's WM_CREATE saw: its mp1, its mp2 copied, how many
   messages it had before (the dialog's WM_INITDLG counts those). */
typedef struct { int seen; MPARAM mp1; int has_cs; CREATESTRUCT cs; } SEEN;
static SEEN made, client_ok, client_veto, item, veto_item, page_item, page_veto;
/* The later items an item found in its dialog, while it was made. */
static int later_items = 0, page_later_items = 0, page_initdlg_after = -1;
static ULONG page_word = 0;
static int n_initdlg_before_items = 0, n_creates = 0;
static int item_order = 0, veto_order = 0;
static ULONG item_word = 0;

typedef struct { USHORT cb; USHORT magic; } CTLDATA;
static CTLDATA ctl = { sizeof( CTLDATA ), 0x4242 };
static const char made_text[] = "Made";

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
    char *p = append_str( append_str( line, "pm_create_test: " ), what );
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

static int same( PSZ s, const char *want ) { return s != NULL && strcmp( (char *)s, want ) == 0; }

static void record( SEEN *s, MPARAM mp1, MPARAM mp2 )
{
    s->seen++;
    s->mp1 = mp1;
    s->has_cs = mp2 != NULL;
    if( s == &item ) item_order = n_creates + 1;
    if( s == &veto_item ) veto_order = n_creates + 1;
    if( mp2 != NULL ) s->cs = *(PCREATESTRUCT)mp2;
    n_creates++;
}

/* How many of the two items are in the dialog. */
static int later( HWND dlg, USHORT a, USHORT b )
{
    return ( WinWindowFromID( dlg, a ) != NULLHANDLE ) + ( WinWindowFromID( dlg, b ) != NULLHANDLE );
}

/* Keeps its creation; it records by the id it was made with. */
static MRESULT EXPENTRY CreateProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CREATE ) {
        USHORT id = mp2 != NULL ? (USHORT)( (PCREATESTRUCT)mp2 )->id : 0;
        SEEN  *s = id == ID_MADE ? &made : id == ID_ITEM ? &item : id == ID_PITEM ? &page_item : &client_ok;
        record( s, mp1, mp2 );
        if( s == &item && mp1 != NULL ) item_word = ( (USHORT *)mp1 )[2];
        if( s == &item ) later_items = later( s->cs.hwndParent, ID_VETO, ID_OK );
        if( s == &page_item && mp1 != NULL ) page_word = ( (USHORT *)mp1 )[2];
        if( s == &page_item ) page_later_items = later( s->cs.hwndParent, ID_PVETO, ID_PLAST );
        return (MRESULT)FALSE;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* Refuses its creation. */
static MRESULT EXPENTRY VetoProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CREATE ) {
        USHORT id = mp2 != NULL ? (USHORT)( (PCREATESTRUCT)mp2 )->id : 0;
        record( id == ID_VETO ? &veto_item : id == ID_PVETO ? &page_veto : &client_veto, mp1, mp2 );
        return (MRESULT)TRUE;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY DlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG ) {
        n_initdlg_before_items = item.seen + veto_item.seen;
        check( "dialog: its items' WM_CREATE came before WM_INITDLG", n_initdlg_before_items, 2 );
        check( "... the item's mp1 is its control data", item_word, 0x5A5A );
        check( "... and the CREATESTRUCT's pCtlData", item.cs.pCtlData == (PVOID)item.mp1, TRUE );
        check( "... its id", item.cs.id, ID_ITEM );
        check( "... its parent the dialog", item.cs.hwndParent, hwnd );
        check( "... its owner the dialog", item.cs.hwndOwner == hwnd, TRUE );
        check( "... its text", same( item.cs.pszText, "Item" ), TRUE );
        check( "... its class", same( item.cs.pszClass, "CreateCls" ), TRUE );
        check( "... its style", ( item.cs.flStyle & WS_VISIBLE ) != 0, TRUE );
        check( "... the item is in the dialog", WinWindowFromID( hwnd, ID_ITEM ) != NULLHANDLE, TRUE );
        check( "... each as it was made: the later items were not there yet", later_items, 0 );
        check( "... in template order", item_order != 0 && item_order < veto_order, TRUE );
        check( "... the refusing item was asked", veto_item.seen, 1 );
        check( "... with its own CREATESTRUCT", veto_item.has_cs && veto_item.cs.id == ID_VETO, TRUE );
        {
            PVOID res = NULL;
            ULONG size = 0;
            ULONG at = (ULONG)item.cs.pCtlData;
            DosGetResource( NULLHANDLE, RT_DIALOG, ID_DLG, &res );
            DosQueryResourceSize( NULLHANDLE, RT_DIALOG, ID_DLG, &size );
            check( "... pCtlData points into the template",
                   res != NULL && at >= (ULONG)res && at < (ULONG)res + size, TRUE );
            check( "... and pszText", (ULONG)item.cs.pszText >= (ULONG)res && (ULONG)item.cs.pszText < (ULONG)res + size, TRUE );
        }
        check( "... and is left out of the dialog", WinWindowFromID( hwnd, ID_VETO ) == NULLHANDLE, TRUE );
        check( "... the dialog's other items are there", WinWindowFromID( hwnd, ID_OK ) != NULLHANDLE, TRUE );
        WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( ID_OK ), 0 );
        return (MRESULT)FALSE;
    }
    if( msg == WM_COMMAND ) {
        WinDismissDlg( hwnd, DID_OK );
        return 0;
    }
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY PageProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_INITDLG ) page_initdlg_after = page_item.seen + page_veto.seen;
    return WinDefDlgProc( hwnd, msg, mp1, mp2 );
}

/* A notebook's page dialog: its items as a dialog's. */
static void page_checks( HAB hab )
{
    BOOKPAGEINFO bpi;
    QMSG  q;
    ULONG page;
    HWND  dlg, book = WinCreateWindow( HWND_DESKTOP, WC_NOTEBOOK, "", 0, 0, 0, 300, 200,
                                       NULLHANDLE, HWND_TOP, 9, NULL, NULL );
    page = (ULONG)WinSendMsg( book, BKM_INSERTPAGE, 0, MPFROM2SHORT( BKA_MAJOR, BKA_LAST ) );
    memset( &bpi, 0, sizeof( bpi ) );
    bpi.cb = sizeof( bpi );
    bpi.fl = BFA_PAGEFROMDLGRES;
    bpi.bLoadDlg = TRUE;
    bpi.pfnPageDlgProc = (PFN)PageProc;
    bpi.idPageDlg = ID_PAGE;
    check( "a notebook page's dialog", (LONG)WinSendMsg( book, BKM_SETPAGEINFO, MPFROMLONG( page ), MPFROMP( &bpi ) ), TRUE );
    dlg = (HWND)WinSendMsg( book, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG( page ), 0 );
    check( "... its item got WM_CREATE", page_item.seen, 1 );
    check( "... with its control data", page_word, 0x6B6B );
    check( "... its text", same( page_item.cs.pszText, "PageItem" ), TRUE );
    check( "... its parent the page", page_item.cs.hwndParent == dlg && dlg != NULLHANDLE, TRUE );
    check( "... the later items were not there yet", page_later_items, 0 );
    check( "... the refusing item was asked", page_veto.seen, 1 );
    check( "... and is left out of the page", WinWindowFromID( dlg, ID_PVETO ) == NULLHANDLE, TRUE );
    check( "... the others are there", later( dlg, ID_PITEM, ID_PLAST ), 2 );
    while( page_initdlg_after < 0 && WinPeekMsg( hab, &q, NULLHANDLE, WM_INITDLG, WM_INITDLG, PM_REMOVE ) ) WinDispatchMsg( hab, &q );
    check( "... WM_INITDLG came after them", page_initdlg_after, 2 );
    WinDestroyWindow( book );
}

/* The owner of a notebook, told a page was turned to: the page is whole,
   and so is another one loaded there (review of round fifty-one). */
static HWND  owned_book;
static ULONG owned_page[3];
static int   n_selected = 0, selected_whole = 0, loaded_whole = 0;

static void page_info( BOOKPAGEINFO *bpi, BOOL load )
{
    memset( bpi, 0, sizeof( *bpi ) );
    bpi->cb = sizeof( *bpi );
    bpi->fl = BFA_PAGEFROMDLGRES;
    bpi->bLoadDlg = load;
    bpi->pfnPageDlgProc = (PFN)PageProc;
    bpi->idPageDlg = ID_PAGE;
}

static MRESULT EXPENTRY BookOwnerProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CONTROL && SHORT2FROMMP( mp1 ) == BKN_PAGESELECTED
        && ( (PPAGESELECTNOTIFY)mp2 )->ulPageIdNew == owned_page[1] ) {
        BOOKPAGEINFO bpi;
        n_selected++;
        selected_whole = later( (HWND)WinSendMsg( owned_book, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG( owned_page[1] ), 0 ), ID_PITEM, ID_PLAST );
        page_info( &bpi, TRUE );
        WinSendMsg( owned_book, BKM_SETPAGEINFO, MPFROMLONG( owned_page[2] ), MPFROMP( &bpi ) );
        loaded_whole = later( (HWND)WinSendMsg( owned_book, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG( owned_page[2] ), 0 ), ID_PITEM, ID_PLAST );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static void owned_page_checks( HAB hab )
{
    BOOKPAGEINFO bpi;
    HWND owner;
    int  i;
    WinRegisterClass( hab, "BookOwner", BookOwnerProc, 0, 0 );
    owner = WinCreateWindow( HWND_DESKTOP, "BookOwner", "", 0, 0, 0, 300, 200, NULLHANDLE, HWND_TOP, 8, NULL, NULL );
    owned_book = WinCreateWindow( owner, WC_NOTEBOOK, "", 0, 0, 0, 300, 200, owner, HWND_TOP, 9, NULL, NULL );
    for( i = 0; i < 3; i++ )
        owned_page[i] = (ULONG)WinSendMsg( owned_book, BKM_INSERTPAGE, 0, MPFROM2SHORT( BKA_MAJOR, BKA_LAST ) );
    page_info( &bpi, FALSE );
    WinSendMsg( owned_book, BKM_SETPAGEINFO, MPFROMLONG( owned_page[1] ), MPFROMP( &bpi ) );
    WinSendMsg( owned_book, BKM_TURNTOPAGE, MPFROMLONG( owned_page[1] ), 0 );
    check( "a page turned to: its notebook's owner is told", n_selected, 1 );
    check( "... when all its items are made", selected_whole, 2 );
    check( "a page loaded in that notification is whole at once", loaded_whole, 2 );
    WinDestroyWindow( owner );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    HWND  w, frame, client;
    ULONG fcf = FCF_TITLEBAR | FCF_SHELLPOSITION;
    char  line[48];

    WinRegisterClass( hab, "CreateCls", CreateProc, 0, 0 );
    WinRegisterClass( hab, "VetoCls", VetoProc, 0, 0 );

    /* WinCreateWindow: what it was made with, field by field. */
    w = WinCreateWindow( HWND_DESKTOP, "CreateCls", (PSZ)made_text, WS_CLIPSIBLINGS, 11, 22, 33, 44,
                         NULLHANDLE, HWND_TOP, ID_MADE, &ctl, NULL );
    check( "WinCreateWindow: made", w != NULLHANDLE, TRUE );
    check( "WM_CREATE: mp2 is a CREATESTRUCT", made.has_cs, TRUE );
    check( "... mp1 the control data", made.mp1 == (MPARAM)&ctl, TRUE );
    check( "... pCtlData", made.cs.pCtlData == (PVOID)&ctl, TRUE );
    check( "... pPresParams", made.cs.pPresParams == NULL, TRUE );
    check( "... id", made.cs.id, ID_MADE );
    check( "... hwndInsertBehind", made.cs.hwndInsertBehind, HWND_TOP );
    check( "... hwndOwner", made.cs.hwndOwner, NULLHANDLE );
    check( "... x", made.cs.x, 11 );
    check( "... y", made.cs.y, 22 );
    check( "... cx", made.cs.cx, 33 );
    check( "... cy", made.cs.cy, 44 );
    check( "... flStyle", ( made.cs.flStyle & WS_CLIPSIBLINGS ) != 0, TRUE );
    check( "... pszText", made.cs.pszText == (PSZ)made_text, TRUE );
    check( "... pszClass", same( made.cs.pszClass, "CreateCls" ), TRUE );
    check( "... hwndParent", made.cs.hwndParent, HWND_DESKTOP );
    WinDestroyWindow( w );

    /* WinCreateStdWindow: a client that keeps its creation. */
    client = NULLHANDLE;
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, "CreateCls", "Kept", 0, NULLHANDLE, 0, &client );
    check( "WinCreateStdWindow: made", frame != NULLHANDLE && client != NULLHANDLE, TRUE );
    check( "... the client's CREATESTRUCT", client_ok.has_cs, TRUE );
    check( "... its id FID_CLIENT", client_ok.cs.id, FID_CLIENT );
    check( "... its parent the frame", client_ok.cs.hwndParent == frame, TRUE );
    check( "... its owner the frame", client_ok.cs.hwndOwner == frame, TRUE );
    check( "... its class", same( client_ok.cs.pszClass, "CreateCls" ), TRUE );
    WinDestroyWindow( frame );

    /* ... and one that refuses it. */
    client = (HWND)1;
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fcf, "VetoCls", "Refused", 0, NULLHANDLE, 0, &client );
    check( "a client answering TRUE: WinCreateStdWindow fails", frame, NULLHANDLE );
    check( "... *phwndClient NULLHANDLE", client, NULLHANDLE );
    check( "... the client was asked", client_veto.seen, 1 );
    check( "... the frame is gone", client_veto.has_cs && !WinIsWindow( hab, client_veto.cs.hwndParent ), TRUE );

    /* A dialog's items of the program's classes. */
    WinDlgBox( HWND_DESKTOP, HWND_DESKTOP, DlgProc, NULLHANDLE, ID_DLG, NULL );
    check( "the dialog ran", n_initdlg_before_items, 2 );
    page_checks( hab );
    owned_page_checks( hab );

    append_str( append_long( append_str( append_long( append_str( line, "pm_create_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
