/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_cnrgrid_test.c - WC_CONTAINER, third stage: tree look and moves,
 * grid arrangement, erasing, stacking, context menus, help, the wheel
 *
 * A standard frame at desktop (100, 200), 500 x 340, holds in its client
 * two containers:
 *
 *   TREE (client (8, 8), 230 x 300): the tree view with tree lines
 *     (CA_TREELINE) of "Alpha" { "A1", "A2" { "A21" } }, "Beta" { 20
 *     leaves }, "Gamma"; Alpha's expander is a picture (a TREEITEMDESC with
 *     the folder icon). CM_MOVETREE moves Gamma under Alpha, first.
 *   ICONS (client (246, 8), 240 x 300): the icon view of six records, one
 *     inserted at the bottom of the stacking (RECORDINSERT.zOrder
 *     CMA_BOTTOM), arranged on a 72 x 70 grid (CM_SETGRIDINFO,
 *     CM_ARRANGE CMA_ARRANGEGRID), and with square 2 marked unavailable
 *     (GRIDINFO.pGrid) CMA_USER puts the second icon in square 3;
 *     the other patterns (CMA_BOTTOM, CMA_LEFT, CMA_RIGHT, CMA_PERIMETER);
 *     CM_SNAPTOGRID in the grid view (CV_GRID), CM_SETTEXTVISIBILITY,
 *     CM_QUERYDRAGIMAGE; CM_ERASERECORD and CM_INVALIDATERECORD;
 *     CM_QUERYVIEWPORTRECT(CMA_WORKSPACE); the stacking walked with
 *     CMA_ZORDER; what each message refuses, with its error. It is subclassed and paints its
 *     own background (CA_OWNERPAINTBACKGROUND: CM_PAINTBACKGROUND with an
 *     OWNERBACKGROUND); a direct edit of "Two" (CM_OPENEDIT) is kept when
 *     the focus moves to the tree without a click (CN_REALLOCPSZ).
 *
 * The program checks those, and that WM_CONTEXTMENU and WM_HELP sent to a
 * container give its owner CN_CONTEXTMENU / CN_HELP. The integration test
 * (see tests/integration.rs, CNRGRID_STEPS) then:
 *
 *   clicks button 2 on the first icon          -> CN_CONTEXTMENU, that record;
 *   clicks "Beta" in the tree, presses Shift+F10 -> CN_CONTEXTMENU, Beta;
 *   turns the wheel down two notches over the tree -> CN_SCROLL, and
 *     CN_QUERYDELTA as the end comes near (CNRINFO.cDelta);
 *
 * and closes the window with Alt+F4. Each check is written to stdout:
 *
 *   pm_cnrgrid_test: <name>: ok
 *   pm_cnrgrid_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_cnrgrid_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_WINSTDCNR
#include <os2.h>
#include <string.h>

/* Open Watcom's headers lack it. */
#ifndef PMERR_INVALID_PARAMETERS
#define PMERR_INVALID_PARAMETERS 0x1208
#endif

#define ID_TREE   1
#define ID_ICONS  2
#define MAX_LOG   16

static HAB  hab;
static HWND frame, client, tree, icons;
static PRECORDCORE alpha, a2, beta, gamma, icon_rec[6];
/* The icon view's grid squares (CM_QUERYGRIDINFO / CM_SETGRIDINFO pGrid). */
#define MAX_SQUARES 64
static GRIDSQUARE squares[MAX_SQUARES];
static int  n_checks = 0;
static int  n_passed = 0;
static TREEITEMDESC alpha_desc;

/* CN_CONTEXTMENU / CN_HELP: the control and the record; CN_SCROLL count. */
static USHORT ctx_id[MAX_LOG];
static PRECORDCORE ctx_rec[MAX_LOG];
static int  n_ctx = 0, n_help = 0, n_tree_scroll = 0;
/* CN_QUERYDELTA: how often, and the last NOTIFYDELTA. */
static int   n_delta = 0;
static NOTIFYDELTA delta;
static PRECORDCORE help_rec = NULL;

/* CM_PAINTBACKGROUND: how often, and the last OWNERBACKGROUND. */
static PFNWP old_icons_proc;
static int  n_background = 0;
static HWND bg_hwnd = NULLHANDLE;
static LONG bg_id = 0, bg_width = 0;
/* The edit kept: CN_REALLOCPSZ / CN_ENDEDIT, the new text's room. */
static int  n_realloc = 0, n_endedit = 0;
static char renamed[32];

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
    char *p = append_str( append_str( line, "pm_cnrgrid_test: " ), what );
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

static PRECORDCORE alloc_records( HWND cnr, int n )
{
    return (PRECORDCORE)WinSendMsg( cnr, CM_ALLOCRECORD, MPFROMLONG( 0 ), MPFROMSHORT( n ) );
}

static void name( PRECORDCORE r, PSZ text, HPOINTER icon )
{
    r->pszIcon = r->pszText = r->pszName = r->pszTree = text;
    r->hptrIcon = icon;
}

static ULONG insert( HWND cnr, PRECORDCORE first, ULONG n, PRECORDCORE parent, ULONG z )
{
    RECORDINSERT ri;
    memset( &ri, 0, sizeof( ri ) );
    ri.cb = sizeof( ri );
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.pRecordParent = parent;
    ri.fInvalidateRecord = TRUE;
    ri.zOrder = (USHORT)z;
    ri.cRecordsInsert = n;
    return (ULONG)WinSendMsg( cnr, CM_INSERTRECORD, MPFROMP( first ), MPFROMP( &ri ) );
}

static PRECORDCORE parent_of( HWND cnr, PRECORDCORE r )
{
    return (PRECORDCORE)WinSendMsg( cnr, CM_QUERYRECORD, MPFROMP( r ), MPFROM2SHORT( CMA_PARENT, CMA_ITEMORDER ) );
}

/* A message that is refused: its answer, and why (WinGetLastError). */
static void refused( const char *what, HWND cnr, ULONG msg, MPARAM mp1, MPARAM mp2, LONG want, ULONG error )
{
    char  line[80];
    LONG  got;
    ULONG why;
    WinGetLastError( hab );
    got = LONGFROMMR( WinSendMsg( cnr, msg, mp1, mp2 ) );
    why = WinGetLastError( hab ) & 0xFFFF;
    append_str( append_str( line, what ), " refused" );
    check( line, got == want ? (LONG)why : -2, (LONG)error );
}

static void refusals( void )
{
    PRECORDCORE loose = alloc_records( icons, 1 ), none = (PRECORDCORE)&hab;
    QUERYRECORDRECT qr;
    TREEMOVE tm;
    RECTL    rcl;

    refused( "CM_ALLOCRECORD with 64001 bytes", icons, CM_ALLOCRECORD, MPFROMLONG( 64001 ), MPFROMSHORT( 1 ), 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_FREERECORD of an inserted record", icons, CM_FREERECORD, MPFROMP( &icon_rec[0] ), MPFROMSHORT( 1 ), 0,
             PMERR_RECORD_CURRENTLY_INSERTED );
    refused( "CM_REMOVERECORD of a loose record", icons, CM_REMOVERECORD, MPFROMP( &loose ), MPFROM2SHORT( 1, CMA_FREE ), -1,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_INVALIDATERECORD of a loose record", icons, CM_INVALIDATERECORD, MPFROMP( &loose ), MPFROM2SHORT( 1, 0 ), 0,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_QUERYRECORDINFO of a loose record", icons, CM_QUERYRECORDINFO, MPFROMP( &loose ), MPFROMSHORT( 1 ), 0,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_QUERYRECORD after no record", icons, CM_QUERYRECORD, MPFROMP( none ), MPFROM2SHORT( CMA_NEXT, CMA_ITEMORDER ), -1,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_QUERYRECORDEMPHASIS after no record", icons, CM_QUERYRECORDEMPHASIS, MPFROMP( none ), MPFROMSHORT( CRA_SELECTED ), -1,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_SETRECORDEMPHASIS taking the cursor away", icons, CM_SETRECORDEMPHASIS, MPFROMP( icon_rec[0] ),
             MPFROM2SHORT( FALSE, CRA_CURSORED ), 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_ERASERECORD of a loose record", icons, CM_ERASERECORD, MPFROMP( loose ), 0, 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_EXPANDTREE of no record", tree, CM_EXPANDTREE, MPFROMP( none ), 0, 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_COLLAPSETREE of no record", tree, CM_COLLAPSETREE, MPFROMP( none ), 0, 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_SCROLLWINDOW no way", icons, CM_SCROLLWINDOW, MPFROMSHORT( 1 ), MPFROMLONG( 10 ), 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_ARRANGE in two patterns", icons, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ), MPFROMLONG( CMA_LEFT | CMA_RIGHT ), 0,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_QUERYVIEWPORTRECT of no space", icons, CM_QUERYVIEWPORTRECT, MPFROMP( &rcl ), MPFROM2SHORT( 0, FALSE ), 0,
             PMERR_INVALID_PARAMETERS );
    refused( "CM_QUERYDETAILFIELDINFO after no column", icons, CM_QUERYDETAILFIELDINFO, MPFROMP( none ), MPFROMSHORT( CMA_NEXT ), -1,
             PMERR_INVALID_PARAMETERS );
    memset( &qr, 0, sizeof( qr ) );
    qr.cb = sizeof( qr );
    qr.pRecord = loose;
    qr.fsExtent = CMA_TEXT;
    refused( "CM_QUERYRECORDRECT of a loose record", icons, CM_QUERYRECORDRECT, MPFROMP( &rcl ), MPFROMP( &qr ), 0, PMERR_INVALID_PARAMETERS );
    check( "... an empty rectangle", rcl.xLeft == rcl.xRight && rcl.yBottom == rcl.yTop, TRUE );
    memset( &tm, 0, sizeof( tm ) );
    tm.preccMove = alpha;
    tm.pRecordOrder = (PRECORDCORE)CMA_LAST;
    tm.flMoveSiblings = TRUE;
    refused( "CM_MOVETREE of the first record with its siblings", tree, CM_MOVETREE, MPFROMP( &tm ), 0, 0, PMERR_INVALID_PARAMETERS );
    refused( "CM_SORTRECORD without a function", icons, CM_SORTRECORD, 0, 0, 0, PMERR_COMPARISON_FAILED );
    check( "CM_FREERECORD of the loose record", (LONG)WinSendMsg( icons, CM_FREERECORD, MPFROMP( &loose ), MPFROMSHORT( 1 ) ), TRUE );
}

static LONG arrange( ULONG pattern )
{
    return (LONG)WinSendMsg( icons, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ), MPFROMLONG( pattern ) );
}

/* The patterns of the grid for the six icons on its three columns. */
static void patterns( void )
{
    LONG top_x, top_y;
    arrange( CMA_TOP );
    top_x = icon_rec[0]->ptlIcon.x; top_y = icon_rec[0]->ptlIcon.y;
    check( "CMA_BOTTOM", arrange( CMA_BOTTOM ), TRUE );
    check( "... from the lower left, to the right", icon_rec[0]->ptlIcon.x == top_x && icon_rec[0]->ptlIcon.y < top_y
           && icon_rec[1]->ptlIcon.x == top_x + 72 && icon_rec[1]->ptlIcon.y == icon_rec[0]->ptlIcon.y
           && icon_rec[3]->ptlIcon.y == icon_rec[0]->ptlIcon.y + 70, TRUE );
    check( "CMA_LEFT", arrange( CMA_LEFT ), TRUE );
    check( "... from the upper left, down", icon_rec[0]->ptlIcon.x == top_x && icon_rec[0]->ptlIcon.y == top_y
           && icon_rec[1]->ptlIcon.x == top_x && icon_rec[1]->ptlIcon.y == top_y - 70, TRUE );
    check( "CMA_RIGHT", arrange( CMA_RIGHT ), TRUE );
    check( "... from the upper right, down", icon_rec[0]->ptlIcon.x == top_x + 2 * 72 && icon_rec[0]->ptlIcon.y == top_y
           && icon_rec[1]->ptlIcon.x == top_x + 2 * 72 && icon_rec[1]->ptlIcon.y == top_y - 70, TRUE );
    check( "CMA_PERIMETER", arrange( CMA_PERIMETER ), TRUE );
    check( "... nothing in the middle", icon_rec[2]->ptlIcon.y == top_y && icon_rec[3]->ptlIcon.x == top_x
           && icon_rec[4]->ptlIcon.x == top_x + 2 * 72 && icon_rec[4]->ptlIcon.y == top_y - 70, TRUE );
}

/* CV_GRID: two icons dropped on the second square, which is taken
 * (CMA_UNAVAIL) and then free; the texts. */
static void snap_and_texts( void )
{
    CNRINFO ci;
    QUERYRECORDRECT qr;
    POINTL  square;
    RECTL   with, without;
    RECTL   icon;
    GRIDINFO gi;
    MPARAM  drop;

    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    WinSendMsg( icons, CM_QUERYCNRINFO, MPFROMP( &ci ), MPFROMLONG( sizeof( ci ) ) );
    square = icon_rec[1]->ptlIcon;
    icon_rec[4]->preccNextRecord = icon_rec[3];
    icon_rec[3]->preccNextRecord = NULL;
    refused( "CM_SNAPTOGRID outside the grid view", icons, CM_SNAPTOGRID, MPFROMP( icon_rec[4] ), 0, 0, PMERR_INVALID_PARAMETERS );
    ci.flWindowAttr |= CV_GRID;
    WinSendMsg( icons, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    memset( &qr, 0, sizeof( qr ) );
    qr.cb = sizeof( qr );
    qr.pRecord = icon_rec[1];
    qr.fsExtent = CMA_ICON;
    WinSendMsg( icons, CM_QUERYRECORDRECT, MPFROMP( &icon ), MPFROMP( &qr ) );
    /* Two moves out of the second square, and the others take it. */
    icon_rec[1]->ptlIcon.y -= 3 * 70;
    WinSendMsg( icons, CM_INVALIDATERECORD, MPFROMP( &icon_rec[1] ), MPFROM2SHORT( 1, CMA_NOREPOSITION ) );
    WinMapWindowPoints( icons, HWND_DESKTOP, (PPOINTL)&icon, 1 );
    drop = MPFROM2SHORT( icon.xLeft + 5, icon.yBottom + 5 );
    check( "CM_SNAPTOGRID", (LONG)WinSendMsg( icons, CM_SNAPTOGRID, MPFROMP( icon_rec[4] ), drop ), TRUE );
    check( "... past an unavailable square", icon_rec[4]->ptlIcon.x == square.x - 72 && icon_rec[4]->ptlIcon.y == square.y - 70, TRUE );
    memset( &gi, 0, sizeof( gi ) );
    gi.cb = sizeof( gi );
    WinSendMsg( icons, CM_QUERYGRIDINFO, MPFROMP( &gi ), 0 );
    gi.pGrid = squares;
    WinSendMsg( icons, CM_QUERYGRIDINFO, MPFROMP( &gi ), 0 );
    squares[1].ulState = CMA_AVAIL;
    WinSendMsg( icons, CM_SETGRIDINFO, MPFROMP( &gi ), 0 );
    WinSendMsg( icons, CM_SNAPTOGRID, MPFROMP( icon_rec[4] ), drop );
    check( "... in the square of the drop", icon_rec[4]->ptlIcon.x == square.x && icon_rec[4]->ptlIcon.y == square.y, TRUE );
    check( "... the next past the ones taken", icon_rec[3]->ptlIcon.x == square.x - 72 && icon_rec[3]->ptlIcon.y == square.y - 70, TRUE );
    ci.flWindowAttr &= ~(ULONG)CV_GRID;
    WinSendMsg( icons, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );

    check( "CM_QUERYDRAGIMAGE", (LONG)WinSendMsg( icons, CM_QUERYDRAGIMAGE, MPFROMP( icon_rec[0] ), 0 ), (LONG)icon_rec[0]->hptrIcon );
    qr.pRecord = icon_rec[0];
    qr.fsExtent = CMA_TEXT;
    WinSendMsg( icons, CM_QUERYRECORDRECT, MPFROMP( &with ), MPFROMP( &qr ) );
    check( "CM_SETTEXTVISIBILITY", (LONG)WinSendMsg( icons, CM_SETTEXTVISIBILITY, MPFROMLONG( FALSE ), 0 ), TRUE );
    WinSendMsg( icons, CM_QUERYRECORDRECT, MPFROMP( &without ), MPFROMP( &qr ) );
    check( "... no text beside the icon", without.xRight - without.xLeft < with.xRight - with.xLeft, TRUE );
    WinSendMsg( icons, CM_SETTEXTVISIBILITY, MPFROMLONG( TRUE ), 0 );
}

static void build_tree( void )
{
    static PSZ leaves[20] = { "b01", "b02", "b03", "b04", "b05", "b06", "b07", "b08", "b09", "b10",
                              "b11", "b12", "b13", "b14", "b15", "b16", "b17", "b18", "b19", "b20" };
    HPOINTER folder = WinQuerySysPointer( HWND_DESKTOP, SPTR_FOLDER, FALSE );
    PRECORDCORE top, kids, a21, leaf;
    CNRINFO   ci;
    TREEMOVE  tm;
    int       i;

    tree = WinCreateWindow( client, WC_CONTAINER, "", WS_VISIBLE | CCS_SINGLESEL,
                            8, 8, 230, 300, client, HWND_TOP, ID_TREE, NULL, NULL );
    top = alloc_records( tree, 3 );
    alpha = top; beta = top->preccNextRecord; gamma = beta->preccNextRecord;
    name( alpha, "Alpha", NULLHANDLE ); name( beta, "Beta", NULLHANDLE ); name( gamma, "Gamma", NULLHANDLE );
    alpha_desc.hptrExpanded = folder;
    alpha_desc.hptrCollapsed = folder;
    alpha->pTreeItemDesc = &alpha_desc;
    insert( tree, top, 3, NULL, CMA_TOP );
    kids = alloc_records( tree, 2 );
    a2 = kids->preccNextRecord;
    name( kids, "A1", NULLHANDLE ); name( a2, "A2", NULLHANDLE );
    insert( tree, kids, 2, alpha, CMA_TOP );
    a21 = alloc_records( tree, 1 );
    name( a21, "A21", NULLHANDLE );
    insert( tree, a21, 1, a2, CMA_TOP );
    leaf = alloc_records( tree, 20 );
    kids = leaf;
    for( i = 0; i < 20; i++ ) { name( leaf, leaves[i], NULLHANDLE ); leaf = leaf->preccNextRecord; }
    insert( tree, kids, 20, beta, CMA_TOP );

    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = CV_TREE | CV_TEXT | CA_TREELINE;
    ci.cDelta = 6;
    WinSendMsg( tree, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR | CMA_DELTA ) );
    WinSendMsg( tree, CM_EXPANDTREE, 0, 0 );

    /* Gamma under Alpha, first. */
    tm.preccMove = gamma; tm.preccNewParent = alpha; tm.pRecordOrder = (PRECORDCORE)CMA_FIRST; tm.flMoveSiblings = FALSE;
    check( "CM_MOVETREE", (LONG)WinSendMsg( tree, CM_MOVETREE, MPFROMP( &tm ), 0 ), TRUE );
    check( "... Gamma is Alpha's child", parent_of( tree, gamma ) == alpha, TRUE );
    check( "... its first", (LONG)WinSendMsg( tree, CM_QUERYRECORD, MPFROMP( alpha ),
                                              MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ), (LONG)gamma );
    tm.preccMove = alpha; tm.preccNewParent = a2; tm.pRecordOrder = (PRECORDCORE)CMA_END;
    check( "CM_MOVETREE under its own child fails", (LONG)WinSendMsg( tree, CM_MOVETREE, MPFROMP( &tm ), 0 ), FALSE );
}

/* The icon container, subclassed: it paints its own background. */
static MRESULT EXPENTRY IconsProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == CM_PAINTBACKGROUND ) {
        POWNERBACKGROUND ob = (POWNERBACKGROUND)mp1;
        n_background++;
        bg_hwnd = ob->hwnd;
        bg_id = ob->idWindow;
        bg_width = ob->rclBackground.xRight - ob->rclBackground.xLeft;
        WinFillRect( ob->hps, &ob->rclBackground, CLR_PALEGRAY );
        return (MRESULT)TRUE;
    }
    return old_icons_proc( hwnd, msg, mp1, mp2 );
}

static void build_icons( void )
{
    static PSZ names[6] = { "One", "Two", "Three", "Four", "Five", "Under" };
    HPOINTER file = WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE );
    PRECORDCORE r;
    GRIDINFO    gi;
    CNRINFO     ci;
    QUERYRECFROMRECT q;
    RECTL       ws;
    int         i;

    icons = WinCreateWindow( client, WC_CONTAINER, "", WS_VISIBLE | CCS_EXTENDSEL,
                             246, 8, 240, 300, client, HWND_TOP, ID_ICONS, NULL, NULL );
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = CV_ICON | CA_OWNERPAINTBACKGROUND;
    old_icons_proc = WinSubclassWindow( icons, IconsProc );
    WinSendMsg( icons, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    r = alloc_records( icons, 5 );
    for( i = 0; i < 5; i++ ) { icon_rec[i] = r; name( r, names[i], file ); r = r->preccNextRecord; }
    insert( icons, icon_rec[0], 5, NULL, CMA_TOP );
    icon_rec[5] = alloc_records( icons, 1 );
    name( icon_rec[5], names[5], file );
    insert( icons, icon_rec[5], 1, NULL, CMA_BOTTOM );

    memset( &gi, 0, sizeof( gi ) );
    gi.cb = sizeof( gi );
    gi.cxGrid = 72; gi.cyGrid = 70;
    check( "CM_SETGRIDINFO", (LONG)WinSendMsg( icons, CM_SETGRIDINFO, MPFROMP( &gi ), 0 ), TRUE );
    memset( &gi, 0, sizeof( gi ) );
    gi.cb = sizeof( gi );
    check( "CM_QUERYGRIDINFO", (LONG)WinSendMsg( icons, CM_QUERYGRIDINFO, MPFROMP( &gi ), 0 ), TRUE );
    check( "... cxGrid", gi.cxGrid, 72 );
    check( "... columns", gi.sGridCols, 3 );
    check( "CM_ARRANGE on the grid", (LONG)WinSendMsg( icons, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ), 0 ), TRUE );
    check( "... one square apart", icon_rec[1]->ptlIcon.x - icon_rec[0]->ptlIcon.x, 72 );
    check( "... a row down", icon_rec[0]->ptlIcon.y - icon_rec[3]->ptlIcon.y, 70 );

    /* The grid's squares: square 2 marked unavailable, CMA_USER skips it. */
    if( gi.cGridSquares > 0 && gi.cGridSquares <= MAX_SQUARES ) {
        gi.pGrid = squares;
        check( "CM_QUERYGRIDINFO with pGrid", (LONG)WinSendMsg( icons, CM_QUERYGRIDINFO, MPFROMP( &gi ), 0 ), TRUE );
        check( "... square 2 available, beside square 1",
               squares[1].ulNumber == 2 && squares[1].ulState == CMA_AVAIL
               && squares[1].rctlSquare.xLeft == squares[0].rctlSquare.xRight, TRUE );
        squares[1].ulState = CMA_UNAVAIL;
        check( "CM_SETGRIDINFO marks square 2", (LONG)WinSendMsg( icons, CM_SETGRIDINFO, MPFROMP( &gi ), 0 ), TRUE );
        check( "CM_ARRANGE CMA_USER", (LONG)WinSendMsg( icons, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ),
               MPFROMLONG( CMA_USER ) ), TRUE );
        check( "... Two in square 3, past the unavailable one",
               icon_rec[1]->ptlIcon.x - icon_rec[0]->ptlIcon.x, 2 * 72 );
        gi.pGrid = NULL;
    } else {
        check( "a grid of squares", gi.cGridSquares, -1 );
    }

    /* Stacking: put "Under" where "One" is; One is on top there. */
    icon_rec[5]->ptlIcon = icon_rec[0]->ptlIcon;
    WinSendMsg( icons, CM_INVALIDATERECORD, 0, 0 );
    memset( &q, 0, sizeof( q ) );
    q.cb = sizeof( q );
    q.rect.xLeft = icon_rec[0]->ptlIcon.x + 2; q.rect.yBottom = icon_rec[0]->ptlIcon.y + 2;
    q.rect.xRight = q.rect.xLeft + 4; q.rect.yTop = q.rect.yBottom + 4;
    q.fsSearch = CMA_PARTIAL | CMA_ZORDER;
    check( "CMA_BOTTOM: One on top of Under", (LONG)WinSendMsg( icons, CM_QUERYRECORDFROMRECT,
           MPFROMLONG( CMA_FIRST ), MPFROMP( &q ) ), (LONG)icon_rec[0] );
    WinSendMsg( icons, CM_ARRANGE, MPFROMLONG( CMA_ARRANGEGRID ), 0 );

    check( "CM_ERASERECORD", (LONG)WinSendMsg( icons, CM_ERASERECORD, MPFROMP( icon_rec[2] ), 0 ), TRUE );
    check( "CM_INVALIDATERECORD brings it back", (LONG)WinSendMsg( icons, CM_INVALIDATERECORD, 0, 0 ), TRUE );
    check( "CM_QUERYVIEWPORTRECT (CMA_WORKSPACE)", (LONG)WinSendMsg( icons, CM_QUERYVIEWPORTRECT, MPFROMP( &ws ),
           MPFROM2SHORT( CMA_WORKSPACE, FALSE ) ), TRUE );
    check( "... at the workspace's origin", ws.xLeft == 0 && ws.yBottom == 0 && ws.xRight >= icon_rec[2]->ptlIcon.x + 32
           && ws.yTop >= icon_rec[0]->ptlIcon.y, TRUE );
    check( "CM_QUERYRECORD with CMA_ZORDER: Under is the first", (LONG)WinSendMsg( icons, CM_QUERYRECORD, 0,
           MPFROM2SHORT( CMA_FIRST, CMA_ZORDER ) ), (LONG)icon_rec[5] );
    patterns();
    refusals();
    arrange( CMA_TOP );
    snap_and_texts();
    arrange( CMA_TOP );

    /* WM_CONTEXTMENU and WM_HELP sent to the container. */
    WinSendMsg( icons, CM_SETRECORDEMPHASIS, MPFROMP( icon_rec[4] ), MPFROM2SHORT( TRUE, CRA_CURSORED ) );
    WinSendMsg( icons, WM_HELP, 0, 0 );
    check( "WM_HELP: CN_HELP", n_help, 1 );
    check( "... with the cursored record", (LONG)help_rec, (LONG)icon_rec[4] );
    n_ctx = 0;

    /* A direct edit of "Two", then the focus goes to the tree: kept. */
    {
        CNREDITDATA ed;
        memset( &ed, 0, sizeof( ed ) );
        ed.cb = sizeof( ed );
        ed.hwndCnr = icons;
        ed.pRecord = icon_rec[1];
        check( "CM_OPENEDIT", (LONG)WinSendMsg( icons, CM_OPENEDIT, MPFROMP( &ed ), 0 ), TRUE );
        WinSetWindowText( WinWindowFromID( icons, CID_MLE ), "Renamed" );
        WinSetFocus( HWND_DESKTOP, tree );
    }
}

static void final_checks( void )
{
    check( "context menus", n_ctx, 2 );
    check( "button 2 on One: the icon container", n_ctx > 0 ? ctx_id[0] : 0, ID_ICONS );
    check( "... and One", n_ctx > 0 ? (LONG)ctx_rec[0] : 0, (LONG)icon_rec[0] );
    check( "Shift+F10 in the tree: the tree", n_ctx > 1 ? ctx_id[1] : 0, ID_TREE );
    check( "... and the cursored Beta", n_ctx > 1 ? (LONG)ctx_rec[1] : 0, (LONG)beta );
    check( "the wheel scrolled the tree", n_tree_scroll > 0, TRUE );
    check( "... CN_QUERYDELTA near the end", n_delta, 1 );
    check( "... CMA_DELTABOT", delta.hwndCnr == tree ? (LONG)delta.fDelta : -1, CMA_DELTABOT );
    check( "CM_PAINTBACKGROUND asked", n_background > 0, TRUE );
    check( "... for the icon container", (LONG)bg_hwnd, (LONG)icons );
    check( "... idWindow", bg_id, ID_ICONS );
    check( "... all of its width", bg_width, 240 );
    check( "focus left the edit: CN_REALLOCPSZ", n_realloc, 1 );
    check( "... CN_ENDEDIT", n_endedit, 1 );
    check( "... the new text kept", strcmp( renamed, "Renamed" ) == 0, TRUE );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    case WM_CONTROL:
        switch( SHORT2FROMMP( mp1 ) ) {
        case CN_CONTEXTMENU:
            if( n_ctx < MAX_LOG ) {
                ctx_id[n_ctx] = SHORT1FROMMP( mp1 );
                ctx_rec[n_ctx] = (PRECORDCORE)mp2;
                n_ctx++;
            }
            return 0;
        case CN_HELP:
            n_help++;
            help_rec = (PRECORDCORE)mp2;
            return 0;
        case CN_SCROLL:
            if( SHORT1FROMMP( mp1 ) == ID_TREE ) n_tree_scroll++;
            return 0;
        case CN_QUERYDELTA:
            n_delta++;
            delta = *(PNOTIFYDELTA)mp2;
            return 0;
        case CN_REALLOCPSZ: {
            PCNREDITDATA ed = (PCNREDITDATA)mp2;
            n_realloc++;
            if( ed->cbText > sizeof( renamed ) ) return (MRESULT)FALSE;
            *ed->ppszText = renamed;
            return (MRESULT)TRUE;
        }
        case CN_ENDEDIT:
            n_endedit++;
            return 0;
        }
        return 0;
    case WM_CLOSE:
        final_checks();
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "CnrGridTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "CnrGridTest",
                                "Container trees and grids", WS_VISIBLE, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 500, 340, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    build_tree();
    build_icons();

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_cnrgrid_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
