/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * note.c - Note and M_Note (note.idl): a WPObject subclass as a program
 * writes one, through somidl's bindings and the SDK's libwps (ADR-0129);
 * and Card, a WPAbstract kept in the user profile.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include "note.ih"
#include "note_res.h"

/* Note's own view. */
#define OPEN_NOTE ( OPEN_USER + 1 )

int note_inits, note_uninits, note_class_inits;
int note_views_opened, note_views_closed, note_read_aloud;
int note_page_inits, note_page_undos;

#define NOTE_KEY_TEXT 1

static void set_text( Note *somSelf, const char *text )
{
    NoteData *somThis = NoteGetData( somSelf );
    if( _text ) _wpFreeMem( somSelf, (PBYTE)_text );
    _text = (PSZ)_wpAllocMem( somSelf, strlen( text ) + 1, NULL );
    if( _text ) strcpy( _text, text );
}

SOM_Scope PSZ SOMLINK note_queryText( Note *somSelf )
{
    NoteData *somThis = NoteGetData( somSelf );
    return( _text ? _text : (PSZ)"" );
}

/* The parent first, as the Reference asks. */
SOM_Scope void SOMLINK note_wpInitData( Note *somSelf )
{
    NoteData *somThis = NoteGetData( somSelf );
    Note_parent_WPObject_wpInitData( somSelf );
    _text = 0;
    note_inits++;
}

/* The parent last; the memory of wpAllocMem goes with the object anyway. */
SOM_Scope void SOMLINK note_wpUnInitData( Note *somSelf )
{
    note_uninits++;
    Note_parent_WPObject_wpUnInitData( somSelf );
}

SOM_Scope BOOL SOMLINK note_wpSetup( Note *somSelf, PSZ pszSetupString )
{
    char  text[128];
    ULONG cb = sizeof( text );
    if( !Note_parent_WPObject_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( _wpScanSetupString( somSelf, pszSetupString, "TEXT", text, &cb ) ) set_text( somSelf, text );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK note_wpSaveState( Note *somSelf )
{
    NoteData *somThis = NoteGetData( somSelf );
    return( Note_parent_WPObject_wpSaveState( somSelf )
            && _wpSaveString( somSelf, "Note", NOTE_KEY_TEXT, _text ? _text : (PSZ)"" ) );
}

SOM_Scope BOOL SOMLINK note_wpRestoreState( Note *somSelf, ULONG ulReserved )
{
    char  text[128];
    ULONG cb = sizeof( text );
    if( !Note_parent_WPObject_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( !_wpRestoreString( somSelf, "Note", NOTE_KEY_TEXT, text, &cb ) ) return( FALSE );
    set_text( somSelf, text );
    return( TRUE );
}

/* Note's own view (OPEN_NOTE): a frame whose client keeps the object
 * (its window pointer);
 * closing it takes the view off the in-use list. */
static MRESULT EXPENTRY note_view_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_CLOSE ) {
        Note    *note = (Note *)WinQueryWindowPtr( hwnd, 0 );
        HWND     frame = WinQueryWindow( hwnd, QW_PARENT );
        PUSEITEM u = NULL;
        while( ( u = _wpFindUseItem( note, USAGE_OPENVIEW, u ) ) != NULL ) {
            if( (HWND)( (PVIEWITEM)( u + 1 ) )->handle == frame ) {
                _wpDeleteFromObjUseList( note, u );
                _wpFreeMem( note, (PBYTE)u );
                break;
            }
        }
        note_views_closed++;
        WinDestroyWindow( frame );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

SOM_Scope HWND SOMLINK note_wpOpen( Note *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    ULONG     fl = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND      frame, client;
    PUSEITEM  u;
    PVIEWITEM v;
    if( ulView != OPEN_NOTE ) return( Note_parent_WPObject_wpOpen( somSelf, hwndCnr, ulView, param ) );
    WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), "NoteView", note_view_proc, 0, sizeof( PVOID ) );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &fl, "NoteView", "", 0, NULLHANDLE, 0, &client );
    if( !frame ) return( NULLHANDLE );
    /* A pointer, kept whole in a WE build too. */
    WinSetWindowPtr( client, 0, somSelf );
    u = (PUSEITEM)_wpAllocMem( somSelf, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
    if( !u ) { WinDestroyWindow( frame ); return( NULLHANDLE ); }
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = OPEN_NOTE;
    v->handle = frame;
    _wpAddToObjUseList( somSelf, u );
    _wpRegisterView( somSelf, frame, "Text" );
    note_views_opened++;
    return( frame );
}

/* Note's own pop-up menu item, from its menu resource. */
SOM_Scope BOOL SOMLINK note_wpModifyPopupMenu( Note *somSelf, HWND hwndMenu, HWND hwndCnr, ULONG iPosition )
{
    if( !Note_parent_WPObject_wpModifyPopupMenu( somSelf, hwndMenu, hwndCnr, iPosition ) ) return( FALSE );
    return( _wpInsertPopupMenuItems( somSelf, hwndMenu, iPosition, NULLHANDLE, NOTE_MENU, 0 ) );
}

SOM_Scope BOOL SOMLINK note_wpMenuItemSelected( Note *somSelf, HWND hwndFrame, ULONG ulMenuId )
{
    if( ulMenuId == NOTE_READ ) { note_read_aloud++; return( TRUE ); }
    return( Note_parent_WPObject_wpMenuItemSelected( somSelf, hwndFrame, ulMenuId ) );
}

SOM_Scope PSZ SOMLINK noteM_wpclsQueryTitle( M_Note *somSelf )
{
    (void)somSelf;
    return( "Note pad" );
}

/* Notes cannot be printed: the class's style is the objects' first. */
SOM_Scope ULONG SOMLINK noteM_wpclsQueryStyle( M_Note *somSelf )
{
    return( M_Note_parent_M_WPObject_wpclsQueryStyle( somSelf ) | CLSSTYLE_NEVERPRINT );
}

SOM_Scope void SOMLINK noteM_wpclsInitData( M_Note *somSelf )
{
    M_Note_parent_M_WPObject_wpclsInitData( somSelf );
    note_class_inits++;
}

/* ---- Note's details: its text, sorted backwards ---- */

static CLASSFIELDINFO note_field;
int note_sorts;

/* The Text column's sort function (CLASSFIELDINFO.pfnSort): the two
 * texts, Z before A. */
static LONG EXPENTRY backwards( PVOID a, PVOID b )
{
    note_sorts++;
    return( strcmp( b ? (const char *)b : "", a ? (const char *)a : "" ) );
}

/* The Text column drawn by the class (CLASSFIELDINFO.pfnOwnerDraw,
 * round eight S2): a text starting "draw" is drawn here (a filled
 * rectangle), any other by the container. */
int note_draws, note_compares;
static BOOL EXPENTRY draw_text( HWND hwnd, PVOID item, PVOID value )
{
    POWNERITEM       oi = (POWNERITEM)item;
    PCNRDRAWITEMINFO di = oi ? (PCNRDRAWITEMINFO)(PVOID)(ULONG_PTR)oi->hItem : NULL;
    WPObject        *obj = di && di->pRecord ? (WPObject *)OBJECT_FROM_PREC( (PMINIRECORDCORE)di->pRecord ) : NULL;
    (void)hwnd;
    note_draws++;
    if( value || !obj || !_somIsA( obj, _Note ) || strncmp( NoteGetData( (Note *)obj )->text ? NoteGetData( (Note *)obj )->text : "", "draw", 4 ) != 0 )
        return( FALSE );
    WinFillRect( oi->hps, &oi->rclItem, CLR_BLUE );
    return( TRUE );
}

/* The Text field's comparison for the Include criteria
 * (CLASSFIELDINFO.pfnCompare): by length, not by letters. */
static LONG EXPENTRY by_length( PVOID a, PVOID b )
{
    size_t x = a ? strlen( (const char *)a ) : 0, y = b ? strlen( (const char *)b ) : 0;
    note_compares++;
    return( x == y ? CMP_EQUAL : x > y ? CMP_GREATER : CMP_LESS );
}

/* WPObject's columns, then Text. */
/* Called once from Note's wpclsQueryDetailsInfo linking a chain, when
 * set (round nine S2: a class's query that waits on another thread's). */
void ( *note_query_hook )( void );

SOM_Scope ULONG SOMLINK noteM_wpclsQueryDetailsInfo( M_Note *somSelf, PCLASSFIELDINFO *ppClassFieldInfo, PULONG pSize )
{
    ULONG           n = M_Note_parent_M_WPObject_wpclsQueryDetailsInfo( somSelf, ppClassFieldInfo, pSize );
    PCLASSFIELDINFO f;
    int             hops = 0;
    void          ( *hook )( void ) = note_query_hook;
    /* The query that links a chain (a view's columns), not a size's. */
    if( hook && ppClassFieldInfo ) { note_query_hook = NULL; hook(); }
    DosEnterCritSec();
    memset( &note_field, 0, sizeof( note_field ) );
    note_field.cb = sizeof( note_field );
    note_field.flData = CFA_STRING | CFA_HORZSEPARATOR | CFA_SEPARATOR;
    note_field.flTitle = CFA_LEFT;
    note_field.pTitleData = "Text";
    note_field.ulLenFieldData = sizeof( PSZ );
    note_field.pfnSort = (PFNCOMPARE)(void ( * )( void ))backwards;
    note_field.pfnOwnerDraw = (PFNOWNDRW)(void ( * )( void ))draw_text;
    note_field.pfnCompare = (PFNCOMPARE)(void ( * )( void ))by_length;
    if( ppClassFieldInfo ) {
        if( !*ppClassFieldInfo ) *ppClassFieldInfo = &note_field;
        else {
            for( f = *ppClassFieldInfo; f->pNextFieldInfo && hops < 64; f = f->pNextFieldInfo ) hops++;
            if( !f->pNextFieldInfo ) f->pNextFieldInfo = &note_field;
        }
    }
    DosExitCritSec();
    if( pSize ) *pSize += sizeof( PSZ );
    return( n + 1 );
}

/* Two children of Note, each with a static column linked behind Note's
 * static one, as the Workplace Shell Programming Reference's sample class
 * links its own: a thread asking for the one relinks what the other's
 * is reading, which the sleep makes sure of. */
static ULONG own_column( PCLASSFIELDINFO own, PSZ title, ULONG n, PCLASSFIELDINFO *chain, PULONG size )
{
    PCLASSFIELDINFO f;
    int             hops = 0;
    memset( own, 0, sizeof( *own ) );
    own->cb = sizeof( *own );
    own->flData = CFA_STRING;
    own->flTitle = CFA_LEFT;
    own->pTitleData = title;
    own->ulLenFieldData = sizeof( PSZ );
    if( chain && *chain ) {
        for( f = *chain; f->pNextFieldInfo && hops < 64; f = f->pNextFieldInfo ) hops++;
        f->pNextFieldInfo = own;
        DosSleep( 1 );
    }
    if( size ) *size += sizeof( PSZ );
    return( n + 1 );
}

static CLASSFIELDINFO slip_field, strip_field;

SOM_Scope ULONG SOMLINK slipM_wpclsQueryDetailsInfo( M_Slip *somSelf, PCLASSFIELDINFO *ppClassFieldInfo, PULONG pSize )
{
    ULONG n = M_Slip_parent_M_Note_wpclsQueryDetailsInfo( somSelf, ppClassFieldInfo, pSize );
    return( own_column( &slip_field, "Slip", n, ppClassFieldInfo, pSize ) );
}

SOM_Scope ULONG SOMLINK stripM_wpclsQueryDetailsInfo( M_Strip *somSelf, PCLASSFIELDINFO *ppClassFieldInfo, PULONG pSize )
{
    ULONG n = M_Strip_parent_M_Note_wpclsQueryDetailsInfo( somSelf, ppClassFieldInfo, pSize );
    return( own_column( &strip_field, "Strip", n, ppClassFieldInfo, pSize ) );
}

SOM_Scope BOOL SOMLINK note_wpQueryDetailsData( Note *somSelf, PVOID *ppDetailsData, PULONG pcp )
{
    NoteData *somThis = NoteGetData( somSelf );
    if( !Note_parent_WPObject_wpQueryDetailsData( somSelf, ppDetailsData, pcp ) ) return( FALSE );
    if( ppDetailsData && *ppDetailsData ) {
        PSZ text = _text;
        memcpy( *ppDetailsData, &text, sizeof( text ) );
        *ppDetailsData = (PBYTE)*ppDetailsData + sizeof( text );
    }
    if( pcp ) *pcp += sizeof( PSZ );
    return( TRUE );
}

/* ---- Card: its text in the user profile with the object ---- */

#define CARD_KEY_TEXT 1

static void card_set_text( Card *somSelf, const char *text )
{
    CardData *somThis = CardGetData( somSelf );
    if( _text ) _wpFreeMem( somSelf, (PBYTE)_text );
    _text = (PSZ)_wpAllocMem( somSelf, strlen( text ) + 1, NULL );
    if( _text ) strcpy( _text, text );
}

SOM_Scope PSZ SOMLINK card_cardText( Card *somSelf )
{
    CardData *somThis = CardGetData( somSelf );
    return( _text ? _text : (PSZ)"" );
}

SOM_Scope BOOL SOMLINK card_wpSetup( Card *somSelf, PSZ pszSetupString )
{
    char  text[128];
    ULONG cb = sizeof( text );
    if( !Card_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( _wpScanSetupString( somSelf, pszSetupString, "TEXT", text, &cb ) ) card_set_text( somSelf, text );
    return( TRUE );
}

SOM_Scope BOOL SOMLINK card_wpSaveState( Card *somSelf )
{
    CardData *somThis = CardGetData( somSelf );
    return( Card_parent_WPAbstract_wpSaveState( somSelf )
            && _wpSaveString( somSelf, "Card", CARD_KEY_TEXT, _text ? _text : (PSZ)"" ) );
}

SOM_Scope BOOL SOMLINK card_wpRestoreState( Card *somSelf, ULONG ulReserved )
{
    char  text[128];
    ULONG cb = sizeof( text );
    if( !Card_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreString( somSelf, "Card", CARD_KEY_TEXT, text, &cb ) ) card_set_text( somSelf, text );
    return( TRUE );
}

/* ---- Settings (ADR-0144) ---- */

/* The Text page: a dialog of the program's resources, made with the Note as
 * its creation parameters; Undo comes to it as a command. */
static MRESULT EXPENTRY note_page_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        if( mp2 && _somIsA( (SOMObject *)mp2, _Note ) ) note_page_inits++;
        return( 0 );
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == WPSETTINGS_UNDO ) note_page_undos++;
        return( 0 );
    }
    return( WinDefDlgProc( hwnd, msg, mp1, mp2 ) );
}

/* WPObject's pages, then the Text page above them; its help is the
 * programs' panel. */
SOM_Scope BOOL SOMLINK note_wpAddSettingsPages( Note *somSelf, HWND hwndNotebook )
{
    PAGEINFO pi;
    BOOL     ok = Note_parent_WPObject_wpAddSettingsPages( somSelf, hwndNotebook );
    memset( &pi, 0, sizeof( pi ) );
    pi.cb = sizeof( pi );
    pi.pfnwp = note_page_proc;
    pi.resid = NULLHANDLE;
    pi.dlgid = NOTE_PAGE;
    pi.pCreateParams = somSelf;
    pi.usPageStyleFlags = BKA_MAJOR;
    pi.usPageInsertFlags = BKA_FIRST;
    pi.pszName = "Text";
    pi.idDefaultHelpPanel = 140;
    pi.pszHelpLibraryName = "WPHELP.HLP";
    return( _wpInsertSettingsPage( somSelf, hwndNotebook, &pi ) != 0 && ok );
}

/* A Note has no Window page. */
SOM_Scope ULONG SOMLINK note_wpAddObjectWindowPage( Note *somSelf, HWND hwndNotebook )
{
    (void)somSelf;
    (void)hwndNotebook;
    return( SETTINGS_PAGE_REMOVED );
}
