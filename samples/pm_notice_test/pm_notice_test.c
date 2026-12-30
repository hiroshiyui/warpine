/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_notice_test.c - what a control tells its owner (ADR-0249, round 7c):
 * WM_CONTROL is sent, so the owner has heard it when the call that caused
 * it returns:
 *
 *   - a list box, an entry field, a check box, a combination box and a
 *     spin button changed by the program;
 *   - an owner that changes another control as it hears it, and one that
 *     destroys the control;
 *   - a change made by another thread, for which the owner's thread hears it;
 *   - nothing of it is left in the queue.
 *
 * Each check is written to stdout as "pm_notice_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_notice_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define WM_ASKED  ( WM_USER + 1 )
#define STACK     65536
#define MAX_HEARD 32

enum { ID_LIST = 10, ID_FIELD, ID_CHECK, ID_COMBO, ID_SPIN, ID_OTHER, ID_DOOMED };

static HAB  hab;
static HWND frame, client;
static HWND control[ID_DOOMED + 1];
static int  n_checks, n_passed;

/* What the owner has heard: identity and code; the check box's state when
 * it was told; the thread it was told in. */
static struct { USHORT id, code; } heard[MAX_HEARD];
static int   n_heard;
static LONG  state_told = -1;
static ULONG tid_told, tid_main;
static LONG  heard_by_other = -1;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_notice_test: %s: ok\n", name );
    } else {
        printf( "pm_notice_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

static ULONG this_thread( void )
{
    PTIB ptib;
    PPIB ppib;

    DosGetInfoBlocks( &ptib, &ppib );
    return( ptib->tib_ptib2->tib2_ultid );
}

/* How often control `id` was heard with `code` since the last look. */
static LONG times( int id, int code )
{
    int  i;
    LONG n = 0;

    for( i = 0; i < n_heard; i++ ) {
        if( heard[i].id == id && heard[i].code == code ) n++;
    }
    return( n );
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS   hps;
    RECTL rcl;

    switch( msg ) {
    case WM_CONTROL:
        if( n_heard < MAX_HEARD ) {
            heard[n_heard].id = SHORT1FROMMP( mp1 );
            heard[n_heard].code = SHORT2FROMMP( mp1 );
            n_heard++;
        }
        tid_told = this_thread();
        if( SHORT1FROMMP( mp1 ) == ID_CHECK ) {
            state_told = (LONG)SHORT1FROMMR( WinSendMsg( control[ID_CHECK], BM_QUERYCHECK, 0, 0 ) );
        }
        /* One control changed as another is heard. */
        if( SHORT1FROMMP( mp1 ) == ID_OTHER && SHORT2FROMMP( mp1 ) == LN_SELECT ) {
            WinSetWindowText( control[ID_FIELD], (PSZ)"from within" );
        }
        if( SHORT1FROMMP( mp1 ) == ID_DOOMED && SHORT2FROMMP( mp1 ) == LN_SELECT ) {
            WinDestroyWindow( control[ID_DOOMED] );
        }
        return( 0 );
    case WM_ASKED:
        equal( "another thread's change was heard before its call returned", heard_by_other, 1 );
        equal( "by the owner's thread", (LONG)tid_told, (LONG)tid_main );
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

#ifdef __WATCOMC__
typedef ULONG ULONG_PTR;    /* (Open Watcom's header leaves it out.) */
#endif

static VOID APIENTRY other_thread( ULONG_PTR arg )
{
    HAB hab2 = WinInitialize( 0 );
    HMQ hmq2 = WinCreateMsgQueue( hab2, 0 );

    (void)arg;
    n_heard = 0;
    tid_told = 0;
    WinSetWindowText( control[ID_FIELD], (PSZ)"from thread 2" );
    heard_by_other = times( ID_FIELD, EN_CHANGE );
    WinPostMsg( client, WM_ASKED, 0, 0 );
    WinDestroyMsgQueue( hmq2 );
    WinTerminate( hab2 );
}

static void make( int id, PSZ class, ULONG style, LONG x, LONG y, LONG cx, LONG cy )
{
    control[id] = WinCreateWindow( client, class, (PSZ)"", style | WS_VISIBLE, x, y, cx, cy, client, HWND_TOP,
                                   (ULONG)id, NULL, NULL );
}

static void fill_list( HWND list )
{
    WinInsertLboxItem( list, LIT_END, (PSZ)"one" );
    WinInsertLboxItem( list, LIT_END, (PSZ)"two" );
    WinInsertLboxItem( list, LIT_END, (PSZ)"three" );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    TID   tid;
    BOOL  left;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_SHELLPOSITION;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    tid_main = this_thread();
    WinRegisterClass( hab, (PSZ)"Notice", client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)"Notice", (PSZ)"What controls tell", 0, NULLHANDLE,
                                1, &client );
    make( ID_LIST, WC_LISTBOX, 0, 10, 10, 120, 100 );
    make( ID_FIELD, WC_ENTRYFIELD, ES_MARGIN, 150, 80, 120, 20 );
    make( ID_CHECK, WC_BUTTON, BS_AUTOCHECKBOX, 150, 40, 120, 20 );
    make( ID_COMBO, WC_COMBOBOX, CBS_DROPDOWN, 290, 10, 120, 100 );
    make( ID_SPIN, WC_SPINBUTTON, SPBS_MASTER | SPBS_NUMERICONLY, 430, 80, 80, 24 );
    make( ID_OTHER, WC_LISTBOX, 0, 10, 130, 120, 100 );
    make( ID_DOOMED, WC_LISTBOX, 0, 150, 130, 120, 100 );
    fill_list( control[ID_LIST] );
    fill_list( control[ID_COMBO] );
    fill_list( control[ID_OTHER] );
    fill_list( control[ID_DOOMED] );
    WinSendMsg( control[ID_SPIN], SPBM_SETLIMITS, MPFROMLONG( 9 ), MPFROMLONG( 0 ) );

    n_heard = 0;
    WinSendMsg( control[ID_LIST], LM_SELECTITEM, MPFROMSHORT( 1 ), MPFROMSHORT( TRUE ) );
    equal( "a list box's selection was heard before the call returned", times( ID_LIST, LN_SELECT ), 1 );

    n_heard = 0;
    WinSetWindowText( control[ID_FIELD], (PSZ)"changed" );
    equal( "an entry field's text", times( ID_FIELD, EN_CHANGE ), 1 );

    n_heard = 0;
    WinSendMsg( control[ID_CHECK], BM_CLICK, MPFROMSHORT( TRUE ), 0 );
    equal( "a check box's click", times( ID_CHECK, BN_CLICKED ), 1 );
    equal( "with its new state", state_told, 1 );

    n_heard = 0;
    WinSendMsg( control[ID_COMBO], LM_SELECTITEM, MPFROMSHORT( 2 ), MPFROMSHORT( TRUE ) );
    equal( "a combination box's text", times( ID_COMBO, CBN_EFCHANGE ), 1 );

    n_heard = 0;
    WinSendMsg( control[ID_SPIN], SPBM_SPINUP, MPFROMLONG( 1 ), 0 );
    equal( "a spin button's value", times( ID_SPIN, SPBN_CHANGE ), 1 );

    n_heard = 0;
    WinSetFocus( HWND_DESKTOP, control[ID_FIELD] );
    equal( "an entry field's focus", times( ID_FIELD, EN_SETFOCUS ), 1 );
    n_heard = 0;
    WinSetFocus( HWND_DESKTOP, control[ID_LIST] );
    equal( "the loss of it", times( ID_FIELD, EN_KILLFOCUS ), 1 );
    equal( "and who has it now", times( ID_LIST, LN_SETFOCUS ), 1 );

    n_heard = 0;
    WinSendMsg( control[ID_OTHER], LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
    equal( "a change made while another is heard", times( ID_OTHER, LN_SELECT ) * 10 + times( ID_FIELD, EN_CHANGE ), 11 );
    equal( "in that order", n_heard > 0 ? heard[0].id : 0, ID_OTHER );

    n_heard = 0;
    equal( "a control destroyed by its owner as it tells it",
           LONGFROMMR( WinSendMsg( control[ID_DOOMED], LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) ) ), 1 );
    equal( "is gone", (LONG)WinIsWindow( hab, control[ID_DOOMED] ), 0 );

    left = WinPeekMsg( hab, &qmsg, NULLHANDLE, WM_CONTROL, WM_CONTROL, PM_NOREMOVE );
    equal( "none is left in the queue", left ? LONGFROMMP( qmsg.mp1 ) : 0, 0 );

    DosCreateThread( &tid, other_thread, 0, 0, STACK );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    printf( "pm_notice_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
