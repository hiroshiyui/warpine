/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_menukey_test.c - the menu bar from the keyboard under Warpine
 *
 * A frame with a menu bar (File: New, a separator, a disabled item, Open;
 * Edit: Copy, Paste). The integration test drives it with keys only:
 *
 *   F10, Right, Down, Down, Enter   -> Edit / Paste    (WM_COMMAND 202)
 *   F1                              -> WM_HELP to the client
 *   F10, f, Down, Enter             -> File / Open     (WM_COMMAND 102;
 *                                      Down skips the separator and the
 *                                      disabled item)
 *   F10, Esc, then the letter x     -> x reaches the client as WM_CHAR
 *   Alt+F4                          -> closes the window
 *
 * In menu mode the menu takes the keys: the client must see no character
 * but the x. The client also hears the menu: WM_INITMENU for the bar and
 * for the Edit pull-down before it drops, WM_MENUSELECT with the post flag
 * for each chosen item (its TRUE reply lets the command be posted), and
 * WM_MENUEND each time menu mode ends. The View pull-down holds an
 * owner-drawn item: opened with F10, Right, Right, Down, it is measured first
 * (WM_MEASUREITEM, answered 28) and then drawn 28 pels high (WM_DRAWITEM).
 * Its Zoom item has a submenu, which opens as a cascade:
 *
 *   F10, Right, Right, Down, Down, Right, Down, Enter -> View / Zoom / Zoom out
 *                                      (WM_COMMAND 404, WM_INITMENU for
 *                                      Zoom before its cascade opened)
 *   click View, click Zoom, click Zoom in    -> WM_COMMAND 403, by the
 *                                      pointer
 *   click View, pointer over the owner-drawn item, then over Zoom (whose
 *   cascade opens as the pointer rests on it), click
 *   View                            -> the item redrawn highlighted, then
 *                                      plain (WM_DRAWITEM, MIA_HILITED in
 *                                      fsAttribute / fsAttributeOld)
 *   F10, Enter, Enter, Esc, Esc     -> File / New (WM_COMMAND 101), an
 *                                      MIA_NODISMISS item: menu mode goes on
 *                                      (no WM_MENUEND before its command)
 *                                      until the two Escs
 *
 * Before that, main() works on the menu with the MM_* item messages and
 * their macros: WinCheckMenuItem (Copy stays checked, so the golden
 * picture shows its mark), WinEnableMenuItem, WinIsMenuItem*, item text,
 * positions, MM_QUERYITEM, MM_INSERTITEM / MM_DELETEITEM, MM_SETITEMHANDLE,
 * MM_SETITEM, MM_SELECTITEM / MM_QUERYSELITEMID, MM_QUERYITEMRECT (in a
 * cascade too) and the
 * default-item messages; and on the system
 * menu (WinWindowFromID FID_SYSMENU): with Close disabled, SC_CLOSE does
 * nothing. main() also sends MM_STARTMENUMODE / MM_ENDMENUMODE to the
 * FID_MENU window. Each check is written to stdout:
 *
 *   pm_menukey_test: <name>: ok
 *   pm_menukey_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_menukey_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "pm_menukey_test.h"

#define MAX_LOG 16

static int   n_checks = 0;
static int   n_passed = 0;
static ULONG commands[MAX_LOG];
static int   n_commands = 0;
static int   menu_sources = 0;     /* WM_COMMANDs with CMDSRC_MENU, fPointer FALSE */
static int   helps = 0;
static int   measured = 0, drawn = 0, drawn_h = 0;
static int   init_bar = 0, init_edit = 0, chosen_paste = 0, chosen_open = 0, ends = 0;
static int   init_zoom = 0, pointer_sources = 0;
static int   ends_at_new_select = -1, ends_at_new_command = -1;
static int   drawn_on = 0, drawn_off = 0;   /* owner-drawn item highlighted / plain again */
static char  chars[MAX_LOG + 1];
static int   n_chars = 0;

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
    char *p = append_str( line, "pm_menukey_test: " );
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

/* The MM_* item messages, their macros and the system menu. */
static void check_items( HWND frame, HWND client, HWND menu )
{
    char     buf[32];
    MENUITEM mi;
    HWND     sys;
    QMSG     q;

    check( "MM_QUERYITEMCOUNT", SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMCOUNT, 0, 0 ) ), 3 );
    check( "WinCheckMenuItem", WinCheckMenuItem( menu, IDM_COPY, TRUE ), TRUE );
    check( "WinIsMenuItemChecked", WinIsMenuItemChecked( menu, IDM_COPY ) != FALSE, TRUE );
    check( "WinEnableMenuItem(FALSE)", WinEnableMenuItem( menu, IDM_COPY, FALSE ), TRUE );
    check( "WinIsMenuItemEnabled", WinIsMenuItemEnabled( menu, IDM_COPY ), FALSE );
    check( "WinIsMenuItemValid of a disabled item", WinIsMenuItemValid( menu, IDM_COPY ), FALSE );
    WinEnableMenuItem( menu, IDM_COPY, TRUE );
    check( "WinIsMenuItemValid of the disabled resource item", WinIsMenuItemValid( menu, IDM_DISABLED ), FALSE );
    check( "MM_QUERYITEMTEXT", SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMTEXT,
           MPFROM2SHORT( IDM_OPEN, sizeof( buf ) ), MPFROMP( buf ) ) ), 5 );
    check( "  the text", strcmp( buf, "~Open" ), 0 );
    check( "WinSetMenuItemText", WinSetMenuItemText( menu, IDM_NEW, "~New file" ), TRUE );
    check( "MM_QUERYITEMTEXTLENGTH", SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMTEXTLENGTH,
           MPFROMSHORT( IDM_NEW ), 0 ) ), 9 );
    WinSetMenuItemText( menu, IDM_NEW, "~New" );
    check( "MM_ITEMPOSITIONFROMID in a submenu", SHORT1FROMMR( WinSendMsg( menu, MM_ITEMPOSITIONFROMID,
           MPFROM2SHORT( IDM_OPEN, TRUE ), 0 ) ), 3 );
    check( "MM_ITEMIDFROMPOSITION", SHORT1FROMMR( WinSendMsg( menu, MM_ITEMIDFROMPOSITION,
           MPFROMSHORT( 1 ), 0 ) ), IDM_EDIT );
    check( "MM_QUERYITEM", (LONG)WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( IDM_EDIT, FALSE ),
           MPFROMP( &mi ) ), TRUE );
    check( "  its id and submenu style", mi.id == IDM_EDIT && ( mi.afStyle & MIS_SUBMENU ), TRUE );
    check( "  a submenu handle", mi.hwndSubMenu != NULLHANDLE, TRUE );
    {
        /* The pull-down's own handle (ADR-0155): items go into Edit. */
        HWND     edit = mi.hwndSubMenu;
        MENUITEM ni;
        check( "  not the bar's own handle", edit != menu, TRUE );
        check( "MM_QUERYITEMCOUNT on the pull-down", SHORT1FROMMR( WinSendMsg( edit, MM_QUERYITEMCOUNT, 0, 0 ) ), 2 );
        memset( &ni, 0, sizeof( ni ) );
        ni.iPosition = MIT_END;
        ni.afStyle = MIS_TEXT;
        ni.id = 301;
        check( "MM_INSERTITEM into the pull-down", SHORT1FROMMR( WinSendMsg( edit, MM_INSERTITEM, MPFROMP( &ni ),
               MPFROMP( "~Into Edit" ) ) ), 2 );
        check( "  found in the bar's Edit", SHORT1FROMMR( WinSendMsg( menu, MM_ITEMPOSITIONFROMID,
               MPFROM2SHORT( 301, TRUE ), 0 ) ), 2 );
        check( "  the bar keeps its items", SHORT1FROMMR( WinSendMsg( menu, MM_QUERYITEMCOUNT, 0, 0 ) ), 3 );
        check( "MM_DELETEITEM from the pull-down", SHORT1FROMMR( WinSendMsg( edit, MM_DELETEITEM,
               MPFROM2SHORT( 301, FALSE ), 0 ) ), 2 );
    }
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = 300;
    check( "MM_INSERTITEM at the end", SHORT1FROMMR( WinSendMsg( menu, MM_INSERTITEM, MPFROMP( &mi ),
           MPFROMP( "~Extra" ) ) ), 3 );
    check( "MM_DELETEITEM leaves three", SHORT1FROMMR( WinSendMsg( menu, MM_DELETEITEM,
           MPFROM2SHORT( 300, FALSE ), 0 ) ), 3 );
    /* MM_SETITEMHANDLE / MM_SETITEM, read back by MM_QUERYITEM. */
    check( "MM_SETITEMHANDLE", (LONG)WinSendMsg( menu, MM_SETITEMHANDLE, MPFROMSHORT( IDM_COPY ), MPFROMLONG( 0x1234 ) ), TRUE );
    WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( IDM_COPY, TRUE ), MPFROMP( &mi ) );
    check( "  MM_QUERYITEM's hItem", (LONG)mi.hItem, 0x1234 );
    mi.afAttribute |= MIA_CHECKED;
    mi.hItem = 0;
    check( "MM_SETITEM", (LONG)WinSendMsg( menu, MM_SETITEM, MPFROM2SHORT( 0, TRUE ), MPFROMP( &mi ) ), TRUE );
    check( "  its attributes", WinIsMenuItemChecked( menu, IDM_COPY ) != FALSE, TRUE );
    WinCheckMenuItem( menu, IDM_COPY, FALSE );
    /* MM_SELECTITEM / MM_QUERYSELITEMID, then nothing selected again. */
    check( "MM_SELECTITEM", (LONG)WinSendMsg( menu, MM_SELECTITEM, MPFROM2SHORT( IDM_EDIT, FALSE ), MPFROM2SHORT( 0, FALSE ) ), TRUE );
    check( "  MM_QUERYSELITEMID", SHORT1FROMMR( WinSendMsg( menu, MM_QUERYSELITEMID, MPFROM2SHORT( 0, FALSE ), 0 ) ), IDM_EDIT );
    check( "MM_SELECTITEM(MIT_NONE)", (LONG)WinSendMsg( menu, MM_SELECTITEM, MPFROM2SHORT( MIT_NONE, FALSE ), MPFROM2SHORT( 0, FALSE ) ), TRUE );
    check( "  nothing selected", (SHORT)SHORT1FROMMR( WinSendMsg( menu, MM_QUERYSELITEMID, MPFROM2SHORT( 0, FALSE ), 0 ) ), MIT_NONE );
    /* MM_QUERYITEMRECT: the bar's items side by side. */
    {
        RECTL first, second;
        check( "MM_QUERYITEMRECT", (LONG)WinSendMsg( menu, MM_QUERYITEMRECT, MPFROM2SHORT( IDM_FILE, FALSE ), MPFROMP( &first ) ), TRUE );
        WinSendMsg( menu, MM_QUERYITEMRECT, MPFROM2SHORT( IDM_EDIT, FALSE ), MPFROMP( &second ) );
        check( "  the next item starts where it ends", second.xLeft == first.xRight && first.xRight > first.xLeft, TRUE );
    }
    check( "MM_SETDEFAULTITEMID: the bar is no conditional cascade",
           (LONG)WinSendMsg( menu, MM_SETDEFAULTITEMID, MPFROMLONG( IDM_FILE ), 0 ), FALSE );
    check( "  MM_QUERYDEFAULTITEMID 0", (LONG)WinSendMsg( menu, MM_QUERYDEFAULTITEMID, 0, 0 ), 0 );
    /* A cascade below a pull-down: View / Zoom's rows lie to the right of
     * Zoom's row. Then Zoom as a conditional cascade with Zoom in as its
     * default (style and default reset after, for the scripted steps). */
    {
        RECTL zoom, zoomin;
        WinSendMsg( menu, MM_QUERYITEMRECT, MPFROM2SHORT( IDM_ZOOM, TRUE ), MPFROMP( &zoom ) );
        check( "MM_QUERYITEMRECT in a cascade", (LONG)WinSendMsg( menu, MM_QUERYITEMRECT,
               MPFROM2SHORT( IDM_ZOOMIN, TRUE ), MPFROMP( &zoomin ) ), TRUE );
        check( "  beside its row, level with it", zoomin.xLeft > zoom.xLeft && zoomin.yTop == zoom.yTop, TRUE );
        WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( IDM_ZOOM, TRUE ), MPFROMP( &mi ) );
        WinSetWindowBits( mi.hwndSubMenu, QWL_STYLE, MS_CONDITIONALCASCADE, MS_CONDITIONALCASCADE );
        check( "MM_SETDEFAULTITEMID in a conditional cascade",
               (LONG)WinSendMsg( mi.hwndSubMenu, MM_SETDEFAULTITEMID, MPFROMLONG( IDM_ZOOMIN ), 0 ), TRUE );
        check( "  MM_QUERYDEFAULTITEMID", (LONG)WinSendMsg( mi.hwndSubMenu, MM_QUERYDEFAULTITEMID, 0, 0 ), IDM_ZOOMIN );
        WinSetWindowBits( mi.hwndSubMenu, QWL_STYLE, 0, MS_CONDITIONALCASCADE );
        check( "  none without the style", (LONG)WinSendMsg( mi.hwndSubMenu, MM_QUERYDEFAULTITEMID, 0, 0 ), 0 );
    }

    sys = WinWindowFromID( frame, FID_SYSMENU );
    check( "the frame has a system menu window", sys != NULLHANDLE, TRUE );
    check( "  the same one again", WinWindowFromID( frame, FID_SYSMENU ) == sys, TRUE );
    check( "Close can be disabled in it", WinEnableMenuItem( sys, SC_CLOSE, FALSE ), TRUE );
    WinSendMsg( client, WM_SYSCOMMAND, MPFROMSHORT( SC_CLOSE ), MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
    check( "then SC_CLOSE does nothing", WinPeekMsg( WinQueryAnchorBlock( client ), &q, client, WM_CLOSE,
           WM_CLOSE, PM_NOREMOVE ), FALSE );
    WinEnableMenuItem( sys, SC_CLOSE, TRUE );
    WinCheckMenuItem( menu, IDM_COPY, TRUE );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == IDM_NEW ) ends_at_new_command = ends;
        if( n_commands < MAX_LOG )
            commands[n_commands++] = SHORT1FROMMP( mp1 );
        if( SHORT1FROMMP( mp2 ) == CMDSRC_MENU && SHORT2FROMMP( mp2 ) == FALSE )
            menu_sources++;
        if( SHORT1FROMMP( mp2 ) == CMDSRC_MENU && SHORT2FROMMP( mp2 ) == TRUE )
            pointer_sources++;
        return 0;
    case WM_INITMENU:
        if( SHORT1FROMMP( mp1 ) == FID_MENU ) init_bar++;
        if( SHORT1FROMMP( mp1 ) == IDM_EDIT ) init_edit++;
        if( SHORT1FROMMP( mp1 ) == IDM_ZOOM ) init_zoom++;
        break;
    case WM_MENUSELECT:
        if( SHORT2FROMMP( mp1 ) && SHORT1FROMMP( mp1 ) == IDM_PASTE ) chosen_paste++;
        if( SHORT2FROMMP( mp1 ) && SHORT1FROMMP( mp1 ) == IDM_OPEN ) chosen_open++;
        if( SHORT2FROMMP( mp1 ) && SHORT1FROMMP( mp1 ) == IDM_NEW ) ends_at_new_select = ends;
        break;   /* WinDefWindowProc returns TRUE: post the command */
    case WM_MENUEND:
        ends++;
        break;
    case WM_MEASUREITEM:
        if( SHORT1FROMMP( mp1 ) == FID_MENU && ( (POWNERITEM)mp2 )->idItem == IDM_SWATCH ) {
            measured++;
            return MRFROMSHORT( 28 );
        }
        break;
    case WM_DRAWITEM:
        if( SHORT1FROMMP( mp1 ) == FID_MENU ) {
            POWNERITEM oi = (POWNERITEM)mp2;
            if( measured ) drawn++;
            if( ( oi->fsAttribute & MIA_HILITED ) && !( oi->fsAttributeOld & MIA_HILITED ) ) drawn_on++;
            if( !( oi->fsAttribute & MIA_HILITED ) && ( oi->fsAttributeOld & MIA_HILITED ) ) drawn_off++;
            drawn_h = oi->rclItem.yTop - oi->rclItem.yBottom;
            WinFillRect( oi->hps, &oi->rclItem, CLR_BLUE );
            return (MRESULT)TRUE;
        }
        break;
    case WM_HELP:
        helps++;
        return 0;
    case WM_CHAR:
        if( ( SHORT1FROMMP( mp1 ) & ( KC_CHAR | KC_KEYUP ) ) == KC_CHAR && n_chars < MAX_LOG )
            chars[n_chars++] = (char)SHORT1FROMMP( mp2 );
        /* 'c' (the conditional-cascade golden picture): View / Zoom becomes
         * a conditional cascade with Zoom in its default. */
        if( ( SHORT1FROMMP( mp1 ) & ( KC_CHAR | KC_KEYUP ) ) == KC_CHAR && SHORT1FROMMP( mp2 ) == 'c' ) {
            HWND     bar = WinWindowFromID( WinQueryWindow( hwnd, QW_PARENT ), FID_MENU );
            MENUITEM zi;
            if( WinSendMsg( bar, MM_QUERYITEM, MPFROM2SHORT( IDM_ZOOM, TRUE ), MPFROMP( &zi ) ) ) {
                WinSetWindowBits( zi.hwndSubMenu, QWL_STYLE, MS_CONDITIONALCASCADE, MS_CONDITIONALCASCADE );
                WinSendMsg( zi.hwndSubMenu, MM_SETDEFAULTITEMID, MPFROMLONG( IDM_ZOOMIN ), 0 );
            }
        }
        break;
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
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
    HWND  frame, client, menu;
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_MENU | FCF_BORDER;
    char  line[64], *p;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "MenuKeyTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, "MenuKeyTest",
                                "PM Menu Key Test", WS_VISIBLE, NULLHANDLE, ID_MAIN, &client );
    menu = WinWindowFromID( frame, FID_MENU );
    check( "the frame has a menu bar", menu != NULLHANDLE, TRUE );
    check( "MM_STARTMENUMODE", (LONG)WinSendMsg( menu, MM_STARTMENUMODE, MPFROMSHORT( TRUE ), 0 ), TRUE );
    WinSendMsg( menu, MM_ENDMENUMODE, MPFROMSHORT( TRUE ), 0 );
    check_items( frame, client, menu );
    check( "MM_SETITEMATTR makes New MIA_NODISMISS",
           (LONG)WinSendMsg( menu, MM_SETITEMATTR, MPFROM2SHORT( IDM_NEW, TRUE ),
                             MPFROM2SHORT( MIA_NODISMISS, MIA_NODISMISS ) ), TRUE );
    WinSetFocus( HWND_DESKTOP, client );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    chars[n_chars] = '\0';
    check( "five commands chosen", n_commands, 5 );
    check( "  Edit / Paste", commands[0], IDM_PASTE );
    check( "  File / Open (the separator and disabled item skipped)", commands[1], IDM_OPEN );
    check( "  four from the menu by keyboard", menu_sources, 4 );
    check( "  View / Zoom / Zoom out from the cascade", commands[2], IDM_ZOOMOUT );
    check( "  Zoom in from the cascade, by the pointer", commands[3], IDM_ZOOMIN );
    check( "  one by the pointer", pointer_sources, 1 );
    check( "  File / New, MIA_NODISMISS", commands[4], IDM_NEW );
    check( "  menu mode did not end when New was chosen",
           ends_at_new_select >= 0 && ends_at_new_command == ends_at_new_select, TRUE );
    check( "  it ended with the Escs after", ends > ends_at_new_command, TRUE );
    check( "WM_INITMENU for Zoom before each cascade opened (also by hovering)", init_zoom, 3 );
    check( "F1 posts WM_HELP", helps, 1 );
    check( "WM_INITMENU for the menu bar", init_bar >= 3, TRUE );
    check( "WM_INITMENU for Edit before it dropped", init_edit, 1 );
    check( "WM_MENUSELECT(TRUE) for Paste", chosen_paste, 1 );
    check( "WM_MENUSELECT(TRUE) for Open", chosen_open, 1 );
    check( "WM_MENUEND whenever menu mode ended", ends >= 3, TRUE );
    check( "WM_MEASUREITEM for the owner-drawn item", measured, 1 );
    check( "WM_DRAWITEM after it", drawn >= 1, TRUE );
    check( "  in a row of the measured height", drawn_h, 28 );
    check( "the owner-drawn item redrawn highlighted: twice by key, once by the pointer", drawn_on, 3 );
    check( "  and plain again as often", drawn_off, 3 );
    check( "the client saw one character", n_chars, 1 );
    check( "  the x typed after Esc", chars[0], 'x' );

    p = append_str( line, "pm_menukey_test: done " );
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
