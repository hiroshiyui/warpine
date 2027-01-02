/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_menulook_test.c - how the items of a menu lie and look, and what the
 * user finds in containers and notebooks with the pointer (ADR-0249):
 *
 *   - MIS_BITMAP items show their bitmap, in the menu bar, a pull-down and
 *     a pop-up menu, and make their row as high as it is;
 *   - MIS_BREAK and MIS_BREAKSEPARATOR begin a new column of a submenu and a
 *     new row of a menu bar; MIS_BUTTONSEPARATOR items come last, after a
 *     line, and the cursor does not go to them;
 *   - MIS_OWNERDRAW items are measured and drawn by the owner in the bar and
 *     in a pop-up menu as in a pull-down, and drawn again when they are lit
 *     or checked;
 *   - MIA_FRAMED, and of a group's MIS_SINGLE items one is checked;
 *   - CM_ARRANGE with CMA_ARRANGESELECTED: button 1 says where;
 *   - button 2 on the tab of a new notebook lists its pages.
 *
 * The integration test clicks and types (MENULOOK_STEPS). Each check is
 * written to stdout as "pm_menulook_test: <name>: ok" or "...: FAIL got
 * <value> want <value>", followed by "pm_menulook_test: done
 * <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDCNR
#define INCL_WINSTDBOOK
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define ID_FILE    100
#define ID_OPEN    101
#define ID_SAVE    102
#define ID_PICTURE 103
#define ID_SMALL   104
#define ID_LARGE   105
#define ID_DRAWN   106
#define ID_EXIT    107
#define ID_STAR    200
#define ID_MOOD    300
#define ID_SECOND  400
#define ID_HELP    500
#define ID_POPUP   600
#define ID_ONE     601
#define ID_TWO     602
#define ID_THREE   603
#define ID_FOUR    604
#define ID_CNR     700
#define ID_BOOK    701

#define PIC_W 30
#define PIC_H 26
#define MOOD_W 44
#define MOOD_H 28

#define DEEP( id )  MPFROM2SHORT( id, TRUE )

static HAB     hab;
static HWND    frame, client, bar, file, popup, cnr, book;
static HBITMAP star;
static int     n_checks, n_passed;
static int     measured, drawn, lit, unlit, commands, page_turns;
static ULONG   checked_then;
static ULONG   second_page;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_menulook_test: %s: ok\n", name );
    } else {
        printf( "pm_menulook_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

static LONG ask( HWND menu, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    return( (SHORT)SHORT1FROMMR( WinSendMsg( menu, msg, mp1, mp2 ) ) );
}

static void insert( HWND menu, USHORT id, USHORT style, USHORT attr, HWND sub, HBITMAP hbm, const char *text )
{
    MENUITEM mi;

    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = style;
    mi.afAttribute = attr;
    mi.id = id;
    mi.hwndSubMenu = sub;
    mi.hItem = hbm;
    WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( (PSZ)text ) );
}

static RECTL place( HWND menu, USHORT id )
{
    RECTL r;

    memset( &r, 0, sizeof( r ) );
    WinSendMsg( menu, MM_QUERYITEMRECT, DEEP( id ), MPFROMP( &r ) );
    return( r );
}

static LONG height( RECTL r ) { return( r.yTop - r.yBottom ); }
static LONG width( RECTL r )  { return( r.xRight - r.xLeft ); }

/* A bitmap of a diamond, PIC_W by PIC_H. */
static HBITMAP make_picture( void )
{
    BITMAPINFOHEADER2 bmp;
    SIZEL   size;
    HDC     hdc;
    HPS     hps;
    HBITMAP hbm;
    POINTL  p[4];

    size.cx = size.cy = 0;
    hdc = DevOpenDC( hab, OD_MEMORY, (PSZ)"*", 0L, NULL, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &size, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    memset( &bmp, 0, sizeof( bmp ) );
    bmp.cbFix = 16;
    bmp.cx = PIC_W;
    bmp.cy = PIC_H;
    bmp.cPlanes = 1;
    bmp.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmp, 0L, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiErase( hps );
    GpiSetColor( hps, CLR_RED );
    p[0].x = PIC_W / 2;  p[0].y = 1;
    p[1].x = PIC_W - 2;  p[1].y = PIC_H / 2;
    p[2].x = PIC_W / 2;  p[2].y = PIC_H - 2;
    p[3].x = 1;          p[3].y = PIC_H / 2;
    GpiBeginArea( hps, BA_BOUNDARY );
    GpiMove( hps, &p[3] );
    GpiPolyLine( hps, 4, p );
    GpiEndArea( hps );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( hbm );
}

/* The owner's drawing: yellow, or blue while it is lit, with a bar for the
   check mark. */
static BOOL draw( POWNERITEM item )
{
    RECTL r = item->rclItem;

    if( item->fsAttribute != item->fsAttributeOld ) {
        if( item->fsAttribute & MIA_HILITED ) lit++; else unlit++;
    } else {
        drawn++;
    }
    checked_then = item->fsAttribute & MIA_CHECKED;
    WinFillRect( item->hps, &r, item->fsAttribute & MIA_HILITED ? CLR_BLUE : CLR_YELLOW );
    if( checked_then ) {
        r.yTop = r.yBottom + 4;
        WinFillRect( item->hps, &r, CLR_RED );
    }
    item->fsAttribute &= ~( MIA_HILITED | MIA_CHECKED );
    item->fsAttributeOld &= ~( MIA_HILITED | MIA_CHECKED );
    return( TRUE );
}

static void build_menus( void )
{
    RECTL a, b, c;
    HWND  none = NULLHANDLE;

    star = make_picture();
    bar = WinCreateMenu( frame, NULL );
    file = WinCreateMenu( HWND_OBJECT, NULL );
    insert( bar, ID_FILE, MIS_TEXT | MIS_SUBMENU, 0, file, 0, "~File" );
    insert( file, ID_OPEN, MIS_TEXT, 0, none, 0, "~Open" );
    insert( file, ID_SAVE, MIS_TEXT, 0, none, 0, "~Save" );
    insert( file, ID_PICTURE, MIS_BITMAP, 0, none, star, "" );
    insert( file, ID_SMALL, MIS_TEXT | MIS_BREAKSEPARATOR | MIS_GROUP | MIS_SINGLE, MIA_CHECKED, none, 0, "S~mall" );
    insert( file, ID_LARGE, MIS_TEXT | MIS_SINGLE, 0, none, 0, "~Large" );
    insert( file, ID_DRAWN, MIS_OWNERDRAW | MIS_BREAK, 0, none, 0, "" );
    insert( file, ID_EXIT, MIS_TEXT | MIS_BUTTONSEPARATOR, 0, none, 0, "E~xit" );
    insert( bar, ID_STAR, MIS_BITMAP, 0, none, star, "" );
    insert( bar, ID_MOOD, MIS_OWNERDRAW, 0, none, 0, "" );
    insert( bar, ID_SECOND, MIS_TEXT | MIS_BREAK, MIA_FRAMED, none, 0, "S~econd row" );
    insert( bar, ID_HELP, MIS_TEXT | MIS_BUTTONSEPARATOR, 0, none, 0, "~Help" );
    WinSendMsg( frame, WM_UPDATEFRAME, MPFROMLONG( FCF_MENU ), 0 );

    a = place( bar, ID_STAR );
    b = place( bar, ID_SECOND );
    c = place( bar, ID_HELP );
    equal( "the bar is high enough for the picture", height( a ) >= PIC_H, TRUE );
    equal( "and wide enough", width( a ) >= PIC_W, TRUE );
    equal( "its row is one height", height( place( bar, ID_FILE ) ), height( a ) );
    equal( "MIS_BREAK begins a second row", b.yTop <= a.yBottom && b.xLeft == place( bar, ID_FILE ).xLeft, TRUE );
    equal( "the button comes last, apart", c.xLeft > b.xRight && c.yTop == b.yTop, TRUE );

    a = place( bar, ID_PICTURE );
    b = place( bar, ID_SMALL );
    c = place( bar, ID_EXIT );
    equal( "a row of the pull-down is as high", height( a ) >= PIC_H && height( b ) == height( a ), TRUE );
    equal( "MIS_BREAKSEPARATOR begins a column", b.xLeft > a.xRight && b.yTop == place( bar, ID_OPEN ).yTop, TRUE );
    equal( "MIS_BREAK another", place( bar, ID_DRAWN ).xLeft >= b.xRight, TRUE );
    equal( "the button lies below all", c.yTop < a.yBottom && c.xLeft <= a.xLeft, TRUE );

    popup = WinCreateMenu( HWND_OBJECT, NULL );
    WinSetWindowUShort( popup, QWS_ID, ID_POPUP );
    insert( popup, ID_ONE, MIS_TEXT, 0, none, 0, "~One" );
    insert( popup, ID_TWO, MIS_BITMAP, 0, none, star, "" );
    insert( popup, ID_THREE, MIS_OWNERDRAW | MIS_BREAKSEPARATOR, 0, none, 0, "" );
    insert( popup, ID_FOUR, MIS_TEXT, 0, none, 0, "~Four" );
}

static PRECORDCORE record[3];

static void build_controls( void )
{
    static CHAR *names[3] = { "Ada", "Bob", "Cy" };
    CNRINFO      info;
    RECORDINSERT ri;
    ULONG        page;
    int          i;

    cnr = WinCreateWindow( client, WC_CONTAINER, (PSZ)"", WS_VISIBLE | CCS_EXTENDSEL | CCS_AUTOPOSITION, 10, 10, 280, 260,
                           client, HWND_TOP, ID_CNR, NULL, NULL );
    memset( &info, 0, sizeof( info ) );
    info.cb = sizeof( info );
    info.flWindowAttr = CV_ICON;
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &info ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    memset( &ri, 0, sizeof( ri ) );
    ri.cb = sizeof( ri );
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.zOrder = CMA_TOP;
    ri.cRecordsInsert = 1;
    ri.fInvalidateRecord = TRUE;
    for( i = 0; i < 3; i++ ) {
        record[i] = (PRECORDCORE)WinSendMsg( cnr, CM_ALLOCRECORD, 0, MPFROMSHORT( 1 ) );
        record[i]->pszIcon = (PSZ)names[i];
        record[i]->hptrIcon = WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE );
        WinSendMsg( cnr, CM_INSERTRECORD, MPFROMP( record[i] ), MPFROMP( &ri ) );
    }
    WinSendMsg( cnr, CM_ARRANGE, 0, 0 );
    WinSendMsg( cnr, CM_SETRECORDEMPHASIS, MPFROMP( record[0] ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );
    WinSendMsg( cnr, CM_SETRECORDEMPHASIS, MPFROMP( record[2] ), MPFROM2SHORT( TRUE, CRA_SELECTED ) );

    book = WinCreateWindow( client, WC_NOTEBOOK, (PSZ)"", WS_VISIBLE | BKS_TABBEDDIALOG | BKS_MAJORTABTOP, 300, 10, 300, 260,
                            client, HWND_TOP, ID_BOOK, NULL, NULL );
    page = (ULONG)WinSendMsg( book, BKM_INSERTPAGE, 0, MPFROM2SHORT( BKA_MAJOR, BKA_LAST ) );
    WinSendMsg( book, BKM_SETTABTEXT, MPFROMLONG( page ), MPFROMP( (PSZ)"First" ) );
    second_page = (ULONG)WinSendMsg( book, BKM_INSERTPAGE, 0, MPFROM2SHORT( BKA_MAJOR, BKA_LAST ) );
    WinSendMsg( book, BKM_SETTABTEXT, MPFROMLONG( second_page ), MPFROMP( (PSZ)"Second" ) );
    page_turns = 0;
}

/* Where record `i` stands. */
static POINTL spot( int i )
{
    return( record[i]->ptlIcon );
}

static void chosen( USHORT id )
{
    commands++;
    switch( commands ) {
    case 1:
        equal( "Down, Right, Down, Enter: the second column", id, ID_LARGE );
        equal( "the single choice is checked", ask( bar, MM_QUERYITEMATTR, DEEP( ID_LARGE ), MPFROMSHORT( MIA_CHECKED ) ), (SHORT)MIA_CHECKED );
        equal( "the other of its group is not", ask( bar, MM_QUERYITEMATTR, DEEP( ID_SMALL ), MPFROMSHORT( MIA_CHECKED ) ), 0 );
        equal( "the owner measured each of its items once", measured, 2 );
        break;
    case 2:
        equal( "End keeps off the button", id, ID_DRAWN );
        break;
    case 3:
        equal( "its letter chooses the button", id, ID_EXIT );
        lit = unlit = drawn = 0;
        WinSendMsg( bar, MM_SETITEMATTR, DEEP( ID_MOOD ), MPFROM2SHORT( MIA_CHECKED, MIA_CHECKED ) );
        break;
    case 4:
        equal( "a click on the owner's item of the bar", id, ID_MOOD );
        equal( "it was drawn when it was checked", drawn > 0, TRUE );
        break;
    case 5:
        equal( "the owner drew what was lit in the pop-up menu", lit > 0, TRUE );
        equal( "the second column of the pop-up menu", id, ID_THREE );
        equal( "its item was measured too", measured, 3 );
        equal( "the user is asked for a place", LONGFROMMR( WinSendMsg( cnr, CM_ARRANGE, MPFROMLONG( CMA_ARRANGESELECTED ),
                                                                         MPFROMLONG( CMA_VERTICAL ) ) ), TRUE );
        equal( "the container has the pointer", WinQueryCapture( HWND_DESKTOP ) == cnr, TRUE );
        break;
    }
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS        hps;
    RECTL      rcl;
    POWNERITEM item;

    switch( msg ) {
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    case WM_MEASUREITEM:
        item = (POWNERITEM)PVOIDFROMMP( mp2 );
        measured++;
        item->rclItem.xRight = item->rclItem.xLeft + MOOD_W;
        return( MRFROMLONG( MOOD_H ) );
    case WM_DRAWITEM:
        return( MRFROMLONG( draw( (POWNERITEM)PVOIDFROMMP( mp2 ) ) ) );
    case WM_BUTTON2DOWN:
        lit = 0;
        equal( "WinPopupMenu", WinPopupMenu( hwnd, hwnd, popup, 320, 380, 0, PU_KEYBOARD | PU_MOUSEBUTTON1 ), TRUE );
        return( (MRESULT)TRUE );
    case WM_COMMAND:
        chosen( SHORT1FROMMP( mp1 ) );
        return( 0 );
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_BOOK && SHORT2FROMMP( mp1 ) == BKN_PAGESELECTED ) page_turns++;
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    static CHAR cls[] = "MenuLookClient";
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST | FCF_SHELLPOSITION;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)cls, (PFNWP)client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)cls, (PSZ)"How menus look", 0, NULLHANDLE, 1, &client );
    build_menus();
    build_controls();
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    equal( "all commands came", commands, 5 );
    equal( "the selected icons stand in a line", spot( 0 ).x, spot( 2 ).x );
    equal( "one below the other", spot( 2 ).y < spot( 0 ).y, TRUE );
    equal( "the container gave the pointer back", WinQueryCapture( HWND_DESKTOP ) != cnr, TRUE );
    equal( "the page list turned to the second page",
           (ULONG)WinSendMsg( book, BKM_QUERYPAGEID, 0, MPFROM2SHORT( BKA_TOP, 0 ) ) == second_page, TRUE );
    equal( "its owner was told", page_turns, 1 );
    WinDestroyWindow( popup );
    WinDestroyWindow( frame );
    GpiDeleteBitmap( star );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_menulook_test: done %d/%d\n", n_passed, n_checks );
    return( n_passed == n_checks ? 0 : 1 );
}
