/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wppick.c - the folder picker of WPObject's pop-up menu (ADR-0129
 * addendum): Copy..., Move... and Create shadow... ask where to, then call
 * wpCopyObject, wpMoveObject or wpCreateShadowObject. The window and its
 * layout are Warpine's own (the Reference documents the actions, not the
 * dialog):
 *
 * - a frame titled with the action, its client holding a tree view of the
 *   folders under C:\ (filled in as it is expanded), a "New name" entry
 *   field (Copy and Move: the copy or the moved object takes that title),
 *   and OK / Cancel push buttons;
 * - it is modeless: the menu item returns at once, OK does the action and
 *   closes the picker, Cancel or Close only closes it; a failed action
 *   sounds WA_ERROR and leaves it open;
 * - the object stays locked while its picker is open.
 */
#define INCL_WIN
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include <wpobject.h>
#include <wpfsys.h>
#include <wpfolder.h>
#include "wpsint.h"

/* The client's window words: the object, the action. */
#define QW_PICK_OBJ    0
#define QW_PICK_ACTION 4
#define PICK_WORDS     8
/* The client's children (apart from the DID_OK / DID_CANCEL buttons). */
#define ID_PICK_TREE   10
#define ID_PICK_NAME   11
/* The client's size, and its parts' places (pels, from the bottom left). */
#define PICK_CX        360
#define PICK_CY        300
#define PICK_MARGIN    8
#define PICK_BUTTON_CX 80
#define PICK_BUTTON_CY 28
#define PICK_ENTRY_CY  22
#define PICK_ROOT      "C:\\"

/* The record selected in the tree (the cursored one without a selection). */
static PMINIRECORDCORE chosen( HWND tree )
{
    PMINIRECORDCORE r = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ),
                                                     MPFROMSHORT( CRA_SELECTED ) );
    if( !r || r == (PMINIRECORDCORE)-1 )
        r = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_CURSORED ) );
    return( r == (PMINIRECORDCORE)-1 ? NULL : r );
}

/* The action into folder `to`, the copy or moved object titled `name` when
 * that is not empty. */
static BOOL act( WPObject *obj, ULONG action, WPFolder *to, const char *name )
{
    WPObject *made;
    switch( action ) {
    case WPMENUID_COPY:
        if( !( made = _wpCopyObject( obj, to, FALSE ) ) ) return( FALSE );
        if( name[0] && strcmp( name, _wpQueryTitle( made ) ) != 0 ) _wpSetTitle( made, (PSZ)name );
        return( TRUE );
    case WPMENUID_MOVE:
        if( !_wpMoveObject( obj, to ) ) return( FALSE );
        if( name[0] && strcmp( name, _wpQueryTitle( obj ) ) != 0 ) _wpSetTitle( obj, (PSZ)name );
        return( TRUE );
    case WPMENUID_CREATESHADOW:
        return( _wpCreateShadowObject( obj, to, FALSE ) != NULL );
    default:
        return( FALSE );
    }
}

/* The tree's records go before the window does (each record's object
 * keeps a use item for it): the deepest first record, again and again. */
static void empty_tree( HWND tree )
{
    PMINIRECORDCORE rec, child;
    while( ( rec = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, 0, MPFROM2SHORT( CMA_FIRST, CMA_ITEMORDER ) ) ) != NULL
           && rec != (PMINIRECORDCORE)-1 ) {
        while( ( child = (PMINIRECORDCORE)WinSendMsg( tree, CM_QUERYRECORD, MPFROMP( rec ),
                                                      MPFROM2SHORT( CMA_FIRSTCHILD, CMA_ITEMORDER ) ) ) != NULL
               && child != (PMINIRECORDCORE)-1 ) {
            rec = child;
        }
        if( !_wpCnrRemoveObject( (WPObject *)OBJECT_FROM_PREC( rec ), tree ) ) return;
    }
}

/* The pickers open in this process: wrp_wps_close_pickers looks for them
 * among the desktop's windows only when there are any (a program that
 * frees objects need not be a PM one). */
static ULONG pickers_open;

static void close_picker( HWND client )
{
    WPObject *obj = (WPObject *)WinQueryWindowPtr( client, QW_PICK_OBJ );
    empty_tree( WinWindowFromID( client, ID_PICK_TREE ) );
    WinSetWindowULong( client, QW_PICK_OBJ, 0 );
    if( obj ) {
        _wpUnlockObject( obj );
        DosEnterCritSec();
        pickers_open--;
        DosExitCritSec();
    }
    WinDestroyWindow( WinQueryWindow( client, QW_PARENT ) );
}

/* The object goes (wpFree): its pickers would keep a dangling pointer. The
 * frames are collected first, as closing one changes the enumeration. */
#define MAX_PICKERS_CLOSED 64
void wrp_wps_close_pickers( WPObject *obj )
{
    HWND  clients[MAX_PICKERS_CLOSED];
    HENUM e;
    HWND  w;
    char  cls[sizeof( WRP_WPS_PICKER_CLASS ) + 1];
    int   n, i;
    do {
        if( pickers_open == 0 ) return;
        n = 0;
        e = WinBeginEnumWindows( HWND_DESKTOP );
        while( n < MAX_PICKERS_CLOSED && ( w = WinGetNextWindow( e ) ) != NULLHANDLE ) {
            HWND client = WinWindowFromID( w, FID_CLIENT );
            if( client && WinQueryClassName( client, sizeof( cls ), cls ) && strcmp( cls, WRP_WPS_PICKER_CLASS ) == 0
                && (WPObject *)WinQueryWindowPtr( client, QW_PICK_OBJ ) == obj ) {
                clients[n++] = client;
            }
        }
        WinEndEnumWindows( e );
        for( i = 0; i < n; i++ ) close_picker( clients[i] );
    } while( n == MAX_PICKERS_CLOSED );
}

static MRESULT EXPENTRY picker_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_PICK_TREE && SHORT2FROMMP( mp1 ) == CN_EXPANDTREE && mp2 ) {
            wrp_wps_tree_expanded( WinWindowFromID( hwnd, ID_PICK_TREE ), (PMINIRECORDCORE)mp2 );
            return( 0 );
        }
        break;
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == DID_OK ) {
            WPObject       *obj = (WPObject *)WinQueryWindowPtr( hwnd, QW_PICK_OBJ );
            PMINIRECORDCORE rec = chosen( WinWindowFromID( hwnd, ID_PICK_TREE ) );
            WPObject       *to = rec ? (WPObject *)OBJECT_FROM_PREC( rec ) : NULL;
            char            name[WP_MAX_TITLE];
            name[0] = '\0';
            WinQueryWindowText( WinWindowFromID( hwnd, ID_PICK_NAME ), sizeof( name ), name );
            if( obj && to && _somIsA( to, _WPFolder )
                && act( obj, WinQueryWindowULong( hwnd, QW_PICK_ACTION ), (WPFolder *)to, name ) ) {
                close_picker( hwnd );
            } else {
                WinAlarm( HWND_DESKTOP, WA_ERROR );
            }
            return( 0 );
        }
        if( SHORT1FROMMP( mp1 ) == DID_CANCEL ) {
            close_picker( hwnd );
            return( 0 );
        }
        return( 0 );
    case WM_CLOSE:
        close_picker( hwnd );
        return( 0 );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, SYSCLR_DIALOGBACKGROUND );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

HWND wrp_wps_pick_folder( WPObject *obj, ULONG action )
{
    ULONG           fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER;
    HWND            frame, client, tree, name;
    const char     *title;
    WPObject       *root;
    PMINIRECORDCORE rec;
    CNRINFO         ci;
    SWP             swp;
    RECTL           r;
    LONG            y;
    switch( action ) {
    case WPMENUID_COPY:         title = "Copy"; break;
    case WPMENUID_MOVE:         title = "Move"; break;
    case WPMENUID_CREATESHADOW: title = "Create shadow"; break;
    default:                    return( NULLHANDLE );
    }
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), WRP_WPS_PICKER_CLASS, picker_proc, CS_SIZEREDRAW, PICK_WORDS );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, WRP_WPS_PICKER_CLASS, (PSZ)title, 0, NULLHANDLE, 0, &client );
    if( !frame ) return( NULLHANDLE );
    /* The frame around a client of PICK_CX × PICK_CY. */
    r.xLeft = r.yBottom = 0;
    r.xRight = PICK_CX;
    r.yTop = PICK_CY;
    WinCalcFrameRect( frame, &r, FALSE );
    WinSetWindowPos( frame, HWND_TOP, 0, 0, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE );
    swp.cx = PICK_CX;
    swp.cy = PICK_CY;
    /* From the bottom: the buttons, the name, the tree above them. */
    WinCreateWindow( client, WC_BUTTON, "OK", WS_VISIBLE | BS_PUSHBUTTON | BS_DEFAULT, PICK_MARGIN, PICK_MARGIN,
                     PICK_BUTTON_CX, PICK_BUTTON_CY, client, HWND_TOP, DID_OK, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, "Cancel", WS_VISIBLE | BS_PUSHBUTTON, 2 * PICK_MARGIN + PICK_BUTTON_CX,
                     PICK_MARGIN, PICK_BUTTON_CX, PICK_BUTTON_CY, client, HWND_TOP, DID_CANCEL, NULL, NULL );
    y = 2 * PICK_MARGIN + PICK_BUTTON_CY;
    name = WinCreateWindow( client, WC_ENTRYFIELD, action == WPMENUID_CREATESHADOW ? "" : _wpQueryTitle( obj ),
                            action == WPMENUID_CREATESHADOW ? ES_MARGIN : WS_VISIBLE | ES_MARGIN | ES_AUTOSCROLL,
                            PICK_MARGIN, y, swp.cx - 2 * PICK_MARGIN, PICK_ENTRY_CY, client, HWND_TOP, ID_PICK_NAME,
                            NULL, NULL );
    WinSendMsg( name, EM_SETTEXTLIMIT, MPFROMSHORT( WP_MAX_TITLE - 1 ), 0 );
    y += PICK_ENTRY_CY + PICK_MARGIN;
    tree = WinCreateWindow( client, WC_CONTAINER, "", WS_VISIBLE | CCS_MINIRECORDCORE | CCS_SINGLESEL,
                            PICK_MARGIN, y, swp.cx - 2 * PICK_MARGIN, swp.cy - y - PICK_MARGIN, client, HWND_TOP,
                            ID_PICK_TREE, NULL, NULL );
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = CV_TREE | CV_ICON | CA_TREELINE;
    WinSendMsg( tree, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    /* The root, its folders one level ahead. */
    root = _wpclsQueryObjectFromPath( _WPFileSystem, PICK_ROOT );
    rec = root ? _wpCnrInsertObject( root, tree, NULL, NULL, NULL ) : NULL;
    if( root ) _wpUnlockObject( root );
    if( !rec ) {
        WinDestroyWindow( frame );
        return( NULLHANDLE );
    }
    wrp_wps_tree_children( tree, rec );
    WinSendMsg( tree, CM_SETRECORDEMPHASIS, MPFROMP( rec ), MPFROM2SHORT( TRUE, CRA_SELECTED | CRA_CURSORED ) );
    _wpLockObject( obj );
    DosEnterCritSec();
    pickers_open++;
    DosExitCritSec();
    WinSetWindowPtr( client, QW_PICK_OBJ, obj );
    WinSetWindowULong( client, QW_PICK_ACTION, action );
    WinShowWindow( frame, TRUE );
    WinSetFocus( HWND_DESKTOP, tree );
    return( frame );
}
