/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * textedit.c - Text Editor, Warpine's plain text editor (ADR-0148).
 *
 * A standard frame whose client holds an MLE. File: New, Open..., Save,
 * Save as... (the standard file dialog), Exit, each asking to save
 * changed text first; Edit: Undo, Redo, Cut, Copy, Paste, Delete, Select all,
 * Find... and Find next (MLM_SEARCH), Replace... (a dialog that stays
 * open: Find next, Replace, and Replace all through MLFSEARCH_CHANGEALL,
 * one change to undo); Options: Word wrap, Font... (the
 * standard font dialog, applied as PP_FONTNAMESIZE), Show toolbar; Help: General help,
 * Keys help, Help index and About, from TEXTEDIT.HLP beside the program
 * (ADR-0150; F1 too, through the help table).
 *
 * The title is the file's name and the program's, with an asterisk while
 * the text is changed (MLM_QUERYCHANGED, followed through MLN_CHANGE).
 * Files are read and written in the encoding chosen under Options >
 * Encoding: the process codepage (as they are), UTF-8, IBM-850 or
 * Windows-1252, converted to and from the process codepage with UCONV's
 * UniUconvToUcs / UniUconvFromUcs. The File menu lists the last files
 * opened or saved. Both are kept in the user profile (application
 * "TextEditor"). A file named on the command line is opened at start.
 *
 * The toolbar (ADR-0148 addendum) above the text: picture push buttons
 * (BS_MINIICON, BS_NOPOINTERFOCUS, so the text keeps the focus) with
 * icons from Warpine's icon library, each sending its menu item's command.
 * The File and Edit menus are drawn by the editor (MIS_OWNERDRAW,
 * WM_MEASUREITEM, WM_DRAWITEM): each row as the system draws a menu row,
 * with the icon library's picture of its command at the left.
 *
 * Undo and Redo step through the MLE's undo history of UNDO_LEVELS
 * changes (ADR-0174: MLM_WRPSETUNDOLEVELS, MLM_WRPREDO), each greyed when
 * it cannot act.
 *
 * What it shows is in the user's languages (ADR-0237): the menu and the
 * dialogs from textedit.rc, the rest from texts.def, translated by
 * texts/<locale>/textedit.po into LANG beside the program.
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_GPI
#include <os2.h>
#include <os2/warpine.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include "textedit.h"
#include "../common/texts.h"

#define CLIENT_CLASS "TextEditClient"
/* The help library, beside the program. */
#define HELP_FILE   "TEXTEDIT.HLP"
/* The largest file opened (bytes). */
#define MAX_FILE    ( 4 * 1024 * 1024 )
/* The user profile's entries: the recent files (one per line) and the
 * encoding (its index in `encodings`). */
#define PRF_APP      "TextEditor"
#define PRF_RECENT   "Recent"
#define PRF_ENCODING "Encoding"
#define PRF_TOOLBAR  "Toolbar"
/* A UTF-8 character of the Basic Multilingual Plane takes 3 bytes. */
#define MAX_BYTES_PER_CHAR 3

static HWND frame = NULLHANDLE, client = NULLHANDLE, mle = NULLHANDLE;
static char file_name[CCHMAXPATH] = "";
static BOOL unix_lines = FALSE;   /* the file ends its lines with LF alone, and keeps doing so */
static char find_text[256] = "";
static char replace_text[256] = "";
static BOOL find_case = FALSE;

/* The encodings of Options > Encoding (IDM_ENC_FIRST on): UCONV's names,
 * "" for the process codepage (files as they are). */
static const char *const encodings[] = { "", "UTF-8", "IBM-850", "IBM-1252" };
#define N_ENCODINGS ( sizeof( encodings ) / sizeof( encodings[0] ) )
static ULONG encoding = 0;

static char recent[RECENT_MAX][CCHMAXPATH];
static int  n_recent = 0;

/* ---- The toolbar's buttons: commands, icons (Breeze names, ADR-0164),
 * names, and a wider gap before each group ---- */
#define TOOLBAR_H      30
#define TOOL_SIZE      26
#define TOOL_GAP       2
#define TOOL_GROUP_GAP 10
#define TOOL_ICON_SIZE 16
static const struct { USHORT id; const char *icon; int name; BOOL group; } tools[] = {
    { IDM_NEW,   "document-new",  T_TOOL_NEW,   FALSE },
    { IDM_OPEN,  "document-open", T_TOOL_OPEN,  FALSE },
    { IDM_SAVE,  "document-save", T_TOOL_SAVE,  FALSE },
    { IDM_UNDO,  "edit-undo",     T_TOOL_UNDO,  TRUE },
    { IDM_REDO,  "edit-redo",     T_TOOL_REDO,  FALSE },
    { IDM_CUT,   "edit-cut",      T_TOOL_CUT,   TRUE },
    { IDM_COPY,  "edit-copy",     T_TOOL_COPY,  FALSE },
    { IDM_PASTE, "edit-paste",    T_TOOL_PASTE, FALSE },
    { IDM_FIND,  "edit-find",     T_TOOL_FIND,  TRUE },
    { IDM_REPLACE, "edit-find-replace", T_TOOL_REPLACE, FALSE },
};
#define N_TOOLS ( sizeof( tools ) / sizeof( tools[0] ) )
static HWND     tool_buttons[N_TOOLS];
static HPOINTER tool_icons[N_TOOLS];
static BOOL     toolbar_shown = TRUE;

/* ---- The File and Edit menus' pictures (ADR-0148 addendum) ---- */
#define MENU_ROW_H     20   /* a 16-pel icon and 2 pels above and below */
#define MENU_ICON_X    5
#define MENU_TEXT_X    26
#define MENU_LABEL_GAP 16   /* between the label and its key text */
#define MENU_RIGHT     18   /* after the key text: the check mark's place */
/* Each owner-drawn item's picture (NULL for none); its text is the menu's.
 * The recent files are drawn from `recent`. */
static const struct { USHORT id; const char *icon; } menu_pics[] = {
    { IDM_NEW,       "document-new" },
    { IDM_OPEN,      "document-open" },
    { IDM_SAVE,      "document-save" },
    { IDM_SAVEAS,    "document-save-as" },
    { IDM_PRINT,     "document-print" },
    { IDM_JOBPROPS,  NULL },
    { IDM_EXIT,      "application-exit" },
    { IDM_UNDO,      "edit-undo" },
    { IDM_REDO,      "edit-redo" },
    { IDM_CUT,       "edit-cut" },
    { IDM_COPY,      "edit-copy" },
    { IDM_PASTE,     "edit-paste" },
    { IDM_DELETE,    "edit-delete" },
    { IDM_SELECTALL, "edit-select-all" },
    { IDM_FIND,      "edit-find" },
    { IDM_FINDNEXT,  NULL },
    { IDM_REPLACE,   "edit-find-replace" },
};
#define N_MENU_PICS ( sizeof( menu_pics ) / sizeof( menu_pics[0] ) )
static HPOINTER menu_icons[N_MENU_PICS];

/* The changes Undo can take back (ADR-0174). */
#define UNDO_LEVELS 100

/* ---- Small helpers ---- */

static BOOL changed( void )
{
    return( (BOOL)LONGFROMMR( WinSendMsg( mle, MLM_QUERYCHANGED, 0, 0 ) ) );
}

/* The title: "name - Text Editor", "*" before it while changed. */
static void update_title( void )
{
    char        title[CCHMAXPATH + TEXT_MAX];
    const char *base = file_name;
    const char *slash = strrchr( file_name, '\\' );
    if( slash ) base = slash + 1;
    snprintf( title, sizeof( title ), "%s%s - %s", changed() ? "*" : "", *base ? base : T( UNTITLED ), T( TITLE ) );
    WinSetWindowText( frame, title );
}

static void message( const char *text, ULONG style )
{
    WinMessageBox( HWND_DESKTOP, frame, (PSZ)text, (PSZ)T( TITLE ), 0, style | MB_MOVEABLE );
}

/* ---- Undo, Redo and the toolbar ---- */

static HWND tool_button( USHORT id )
{
    size_t i;
    for( i = 0; i < N_TOOLS; i++ ) if( tools[i].id == id ) return( tool_buttons[i] );
    return( NULLHANDLE );
}

/* Undo and Redo enabled as they can act, in the menu and the toolbar. */
static void update_undo( void )
{
    HWND menu = WinWindowFromID( frame, FID_MENU );
    BOOL can_undo = SHORT2FROMMR( WinSendMsg( mle, MLM_QUERYUNDO, 0, 0 ) ) != 0;
    BOOL can_redo = (BOOL)LONGFROMMR( WinSendMsg( mle, MLM_WRPQUERYREDO, 0, 0 ) );
    WinEnableMenuItem( menu, IDM_UNDO, can_undo );
    WinEnableMenuItem( menu, IDM_REDO, can_redo );
    if( tool_button( IDM_UNDO ) ) WinEnableWindow( tool_button( IDM_UNDO ), can_undo );
    if( tool_button( IDM_REDO ) ) WinEnableWindow( tool_button( IDM_REDO ), can_redo );
}

/* Undo (`redo` FALSE) or Redo one change of the history. */
static void undo( BOOL redo )
{
    WinSendMsg( mle, redo ? MLM_WRPREDO : MLM_UNDO, 0, 0 );
    update_undo();
}

/* A new text (New, Open): nothing to undo. */
static void reset_undo( void )
{
    WinSendMsg( mle, MLM_RESETUNDO, 0, 0 );
    update_undo();
}

/* The toolbar's buttons, each with its mini-icon as BTNCDATA.hImage. */
static void create_toolbar( void )
{
    size_t   i;
    BTNCDATA bc;
    for( i = 0; i < N_TOOLS; i++ ) {
        tool_icons[i] = WrpLoadIcon( (PCSZ)tools[i].icon, TOOL_ICON_SIZE );
        memset( &bc, 0, sizeof( bc ) );
        bc.cb = sizeof( bc );
        bc.hImage = tool_icons[i];
        tool_buttons[i] = WinCreateWindow( client, WC_BUTTON, (PSZ)app_text( tools[i].name ),
                                           BS_PUSHBUTTON | BS_MINIICON | BS_NOPOINTERFOCUS,
                                           0, 0, TOOL_SIZE, TOOL_SIZE, client, HWND_TOP, tools[i].id, &bc, NULL );
    }
}

/* The text below the toolbar (the whole client without it), the buttons
 * in a row along its top. */
static void layout( LONG cx, LONG cy )
{
    size_t i;
    LONG   x = TOOL_GAP, bar = toolbar_shown ? TOOLBAR_H : 0;
    for( i = 0; i < N_TOOLS; i++ ) {
        if( tools[i].group && i > 0 ) x += TOOL_GROUP_GAP - TOOL_GAP;
        WinSetWindowPos( tool_buttons[i], HWND_TOP, x, cy - TOOLBAR_H + ( TOOLBAR_H - TOOL_SIZE ) / 2,
                         TOOL_SIZE, TOOL_SIZE, SWP_MOVE | SWP_SIZE | ( toolbar_shown ? SWP_SHOW : SWP_HIDE ) );
        x += TOOL_SIZE + TOOL_GAP;
    }
    WinSetWindowPos( mle, HWND_TOP, 0, 0, cx, cy - bar > 0 ? cy - bar : 0, SWP_MOVE | SWP_SIZE );
}

static void toggle_toolbar( void )
{
    RECTL r;
    toolbar_shown = !toolbar_shown;
    WinCheckMenuItem( WinWindowFromID( frame, FID_MENU ), IDM_TOOLBAR, toolbar_shown );
    PrfWriteProfileData( HINI_USERPROFILE, PRF_APP, PRF_TOOLBAR, &toolbar_shown, sizeof( toolbar_shown ) );
    WinQueryWindowRect( client, &r );
    layout( r.xRight, r.yTop );
    WinInvalidateRect( client, NULL, FALSE );
}

/* ---- The menus' pictures ---- */

/* Owner-drawn item `id`'s text into `buf` and its picture (NULLHANDLE for
 * none); FALSE for an item that is not one of ours. */
static BOOL menu_item_text( USHORT id, char *buf, size_t len, HPOINTER *icon )
{
    size_t i;
    *icon = NULLHANDLE;
    if( id >= IDM_RECENT && id < IDM_RECENT + RECENT_MAX ) {
        if( id - IDM_RECENT >= n_recent ) return( FALSE );
        snprintf( buf, len, "~%d %s", id - IDM_RECENT + 1, recent[id - IDM_RECENT] );
        return( TRUE );
    }
    for( i = 0; i < N_MENU_PICS; i++ ) {
        if( menu_pics[i].id != id ) continue;
        buf[0] = '\0';
        WinSendMsg( WinWindowFromID( frame, FID_MENU ), MM_QUERYITEMTEXT, MPFROM2SHORT( id, len ), MPFROMP( buf ) );
        *icon = menu_icons[i];
        return( TRUE );
    }
    return( FALSE );
}

/* The width of `len` bytes of `text` in `hps`'s font. */
static LONG text_w( HPS hps, const char *text, LONG len )
{
    POINTL box[TXTBOX_COUNT];
    if( len <= 0 || !GpiQueryTextBox( hps, len, (PCH)text, TXTBOX_COUNT, box ) ) return( 0 );
    return( box[TXTBOX_CONCAT].x );
}

/* A menu label without its "~", the mnemonic's place in it (-1: none); a
 * byte of that value may also be half of a character. */
static int strip_mnemonic( const char *label, size_t len, char *out, size_t size )
{
    const char *p, *next;
    size_t      n = 0;
    int         at = -1;
    for( p = label; p < label + len; p = next ) {
        next = (const char *)WinNextChar( 0, 0, 0, (PSZ)p );
        if( next <= p ) next = p + 1;
        if( *p == '~' && at < 0 ) { at = (int)n; continue; }
        if( n + (size_t)( next - p ) >= size ) break;
        memcpy( out + n, p, next - p );
        n += next - p;
    }
    out[n] = '\0';
    return( at );
}

/* WM_MEASUREITEM: a row MENU_ROW_H high, as wide as the picture's place,
 * the label, the key text and the room around them. */
static MRESULT measure_menu_item( POWNERITEM oi )
{
    char     text[CCHMAXPATH + 8], label[CCHMAXPATH + 8];
    HPOINTER icon;
    HPS      hps;
    char    *tab;
    LONG     w;
    if( !menu_item_text( (USHORT)oi->idItem, text, sizeof( text ), &icon ) ) return( 0 );
    tab = strchr( text, '\t' );
    strip_mnemonic( text, tab ? (size_t)( tab - text ) : strlen( text ), label, sizeof( label ) );
    hps = WinGetPS( client );
    w = MENU_TEXT_X + text_w( hps, label, (LONG)strlen( label ) ) + MENU_RIGHT;
    if( tab ) w += MENU_LABEL_GAP + text_w( hps, tab + 1, (LONG)strlen( tab + 1 ) );
    WinReleasePS( hps );
    oi->rclItem.xRight = oi->rclItem.xLeft + w;
    oi->rclItem.yTop = oi->rclItem.yBottom + MENU_ROW_H;
    return( MRFROMSHORT( MENU_ROW_H ) );
}

/* RGB colour `sysclr` of the system colour table. */
static LONG sys_rgb( LONG sysclr )
{
    return( WinQuerySysColor( HWND_DESKTOP, sysclr, 0 ) );
}

/* WM_DRAWITEM: the row as the system draws one (the face, or the
 * highlight with its sunken frame), the picture, the label with its
 * mnemonic underlined and the key text at the right; greyed when disabled.
 * Then no attribute is left changed, which says that the highlight is
 * drawn: the system would invert the row otherwise. */
static MRESULT draw_menu_item( POWNERITEM oi )
{
    char        text[CCHMAXPATH + 8], label[CCHMAXPATH + 8];
    HPOINTER    icon;
    HPS         hps = oi->hps;
    RECTL       r = oi->rclItem, edge;
    BOOL        lit = ( oi->fsAttribute & MIA_HILITED ) != 0;
    BOOL        off = ( oi->fsAttribute & MIA_DISABLED ) != 0;
    FONTMETRICS fm;
    POINTL      pt;
    char       *tab;
    int         mn;
    LONG        y, h = r.yTop - r.yBottom;
    if( !menu_item_text( (USHORT)oi->idItem, text, sizeof( text ), &icon ) ) return( (MRESULT)FALSE );
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    WinFillRect( hps, &r, sys_rgb( SYSCLR_MENU ) );
    if( lit ) {
        edge = r;
        edge.xLeft += 1;
        edge.xRight -= 1;
        WinFillRect( hps, &edge, sys_rgb( SYSCLR_MENUHILITEBGND ) );
        /* The sunken frame: dark above and at the left, light below and
         * at the right. */
        GpiSetColor( hps, sys_rgb( SYSCLR_BUTTONDARK ) );
        pt.x = edge.xLeft; pt.y = edge.yBottom; GpiMove( hps, &pt );
        pt.y = edge.yTop - 1; GpiLine( hps, &pt );
        pt.x = edge.xRight - 1; GpiLine( hps, &pt );
        GpiSetColor( hps, sys_rgb( SYSCLR_BUTTONLIGHT ) );
        pt.y = edge.yBottom; GpiLine( hps, &pt );
        pt.x = edge.xLeft + 1; GpiLine( hps, &pt );
    }
    if( icon ) WinDrawPointer( hps, r.xLeft + MENU_ICON_X, r.yBottom + ( h - 16 ) / 2, icon, off ? DP_HALFTONED : DP_NORMAL );
    GpiSetColor( hps, sys_rgb( off ? SYSCLR_MENUDISABLEDTEXT : lit ? SYSCLR_MENUHILITE : SYSCLR_MENUTEXT ) );
    GpiQueryFontMetrics( hps, sizeof( fm ), &fm );
    y = r.yBottom + ( h - fm.lMaxBaselineExt ) / 2 + fm.lMaxDescender;
    tab = strchr( text, '\t' );
    mn = strip_mnemonic( text, tab ? (size_t)( tab - text ) : strlen( text ), label, sizeof( label ) );
    pt.x = r.xLeft + MENU_TEXT_X; pt.y = y;
    GpiCharStringAt( hps, &pt, (LONG)strlen( label ), label );
    if( mn >= 0 && label[mn] ) {
        POINTL u;
        u.x = r.xLeft + MENU_TEXT_X + text_w( hps, label, mn );
        u.y = y - 2;
        GpiMove( hps, &u );
        u.x += text_w( hps, label + mn, 1 ) - 1;
        GpiLine( hps, &u );
    }
    if( tab ) {
        pt.x = r.xRight - MENU_RIGHT - text_w( hps, tab + 1, (LONG)strlen( tab + 1 ) );
        pt.y = y;
        GpiCharStringAt( hps, &pt, (LONG)strlen( tab + 1 ), tab + 1 );
    }
    oi->fsAttributeOld = oi->fsAttribute;
    return( (MRESULT)TRUE );
}

/* ---- Help (ADR-0150) ---- */

static HWND help = NULLHANDLE;
static char help_path[CCHMAXPATH] = "";

/* The help library's path beside the program (its module name's
 * directory); FALSE when it is not there. */
static BOOL find_help_library( void )
{
    PTIB        tib;
    PPIB        pib;
    FILESTATUS3 fs;
    char       *slash;

    DosGetInfoBlocks( &tib, &pib );
    if( DosQueryModuleName( pib->pib_hmte, sizeof( help_path ), help_path ) != NO_ERROR ) return( FALSE );
    slash = strrchr( help_path, '\\' );
    if( !slash || (size_t)( slash + 1 - help_path ) + sizeof( HELP_FILE ) > sizeof( help_path ) ) return( FALSE );
    strcpy( slash + 1, HELP_FILE );
    return( DosQueryPathInfo( help_path, FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR );
}

/* A help instance for the library and the help table, for the frame. */
static void create_help( HAB hab )
{
    HELPINIT hinit;

    if( !find_help_library() ) return;
    memset( &hinit, 0, sizeof( hinit ) );
    hinit.cb = sizeof( hinit );
    hinit.phtHelpTable = (PHELPTABLE)MAKELONG( HELP_TABLE, 0xFFFF );
    hinit.pszHelpWindowTitle = (PSZ)T( HELP_TITLE );
    hinit.pszHelpLibraryName = help_path;
    help = WinCreateHelpInstance( hab, &hinit );
    if( help && !WinAssociateHelpInstance( help, frame ) ) {
        WinDestroyHelpInstance( help );
        help = NULLHANDLE;
    }
}

/* `msg` to the help instance: HM_DISPLAY_HELP shows `panel`. */
static void show_help( ULONG msg, USHORT panel )
{
    if( !help ) {
        char text[TEXT_MAX + sizeof( HELP_FILE )];
        snprintf( text, sizeof( text ), T( NO_HELP ), HELP_FILE );
        message( text, MB_OK | MB_INFORMATION );
        return;
    }
    if( msg == HM_DISPLAY_HELP ) {
        WinSendMsg( help, HM_DISPLAY_HELP, MPFROMSHORT( panel ), MPFROMSHORT( HM_RESOURCEID ) );
    } else {
        WinSendMsg( help, msg, 0, 0 );
    }
}

/* ---- Encodings ---- */

/* Asks whether to go on although `n` characters would be lost, which
 * `question` says with their number; TRUE for Yes. */
static BOOL may_lose( size_t n, const char *question )
{
    char text[TEXT_MAX + 32];
    snprintf( text, sizeof( text ), question, (unsigned long)n );
    return( WinMessageBox( HWND_DESKTOP, frame, (PSZ)text, (PSZ)T( TITLE ), 0,
                           MB_YESNO | MB_WARNING | MB_DEFBUTTON2 | MB_MOVEABLE ) == MBID_YES );
}

/* A conversion object for codepage `name` ("" is the process codepage);
 * NULL when UCONV has none. */
static UconvObject uconv_object( const char *name )
{
    UniChar     ucs[32];
    UconvObject obj = NULL;
    size_t      i;
    for( i = 0; i + 1 < sizeof( ucs ) / sizeof( ucs[0] ) && name[i]; i++ ) ucs[i] = (unsigned char)name[i];
    ucs[i] = 0;
    return( UniCreateUconvObject( ucs, &obj ) == ULS_SUCCESS ? obj : NULL );
}

/* `len` bytes of `in`, from codepage `from` to codepage `to`: a new,
 * NUL-terminated buffer the caller frees, its length in `*out_len` and the
 * characters `to` lacks (written as its substitution character) in
 * `*lost`; NULL when the text is not valid in `from` or a codepage is
 * unknown. */
static char *convert( const char *from, const char *to, const char *in, size_t len, size_t *out_len, size_t *lost )
{
    UconvObject src = uconv_object( from ), dst = uconv_object( to );
    UniChar    *ucs = malloc( ( len + 1 ) * sizeof( UniChar ) );
    char       *out = malloc( len * MAX_BYTES_PER_CHAR + 1 );
    char       *result = NULL;
    if( src && dst && ucs && out ) {
        void    *ip = (void *)in;
        size_t   il = len, ul = len + 1, subs = 0, n_ucs, ol = len * MAX_BYTES_PER_CHAR;
        UniChar *up = ucs;
        if( UniUconvToUcs( src, &ip, &il, &up, &ul, &subs ) == ULS_SUCCESS && il == 0 ) {
            void *op = out;
            n_ucs = (size_t)( up - ucs );
            up = ucs;
            subs = 0;
            if( UniUconvFromUcs( dst, &up, &n_ucs, &op, &ol, &subs ) == ULS_SUCCESS ) {
                *lost = subs;
                *out_len = (size_t)( (char *)op - out );
                out[*out_len] = '\0';
                result = out;
                out = NULL;
            }
        }
    }
    if( src ) UniFreeUconvObject( src );
    if( dst ) UniFreeUconvObject( dst );
    free( ucs );
    free( out );
    return( result );
}

/* `*text` (`*len` bytes) from the file's encoding to the process codepage
 * (`to_file` FALSE) or back; FALSE when it cannot be converted. `*lost`:
 * the characters the target codepage lacks, now its substitution character. */
static BOOL recode( char **text, size_t *len, BOOL to_file, size_t *lost )
{
    char  *done;
    size_t n = 0;
    *lost = 0;
    if( !*encodings[encoding] ) return( TRUE );
    done = to_file ? convert( "", encodings[encoding], *text, *len, &n, lost )
                   : convert( encodings[encoding], "", *text, *len, &n, lost );
    if( !done ) return( FALSE );
    free( *text );
    *text = done;
    *len = n;
    return( TRUE );
}

static void check_encoding( void )
{
    HWND  menu = WinWindowFromID( frame, FID_MENU );
    ULONG i;
    for( i = 0; i < N_ENCODINGS; i++ )
        WinSendMsg( menu, MM_SETITEMATTR, MPFROM2SHORT( IDM_ENC_FIRST + i, TRUE ),
                    MPFROM2SHORT( MIA_CHECKED, i == encoding ? MIA_CHECKED : 0 ) );
}

static void choose_encoding( ULONG index )
{
    encoding = index;
    PrfWriteProfileData( HINI_USERPROFILE, PRF_APP, PRF_ENCODING, &encoding, sizeof( encoding ) );
    check_encoding();
}

/* ---- Recent files ---- */

/* The File menu's recent items, inserted after Save as through the
 * pull-down's handle: a separator, then "~1 name" … for each recent file. */
static void show_recent( void )
{
    HWND     menu = WinWindowFromID( frame, FID_MENU ), file;
    MENUITEM mi;
    SHORT    at;
    char     text[CCHMAXPATH + 8];
    int      i;
    if( !WinSendMsg( menu, MM_QUERYITEM, MPFROM2SHORT( IDM_FILE, FALSE ), MPFROMP( &mi ) ) || !mi.hwndSubMenu ) return;
    file = mi.hwndSubMenu;
    for( i = 0; i < RECENT_MAX; i++ )
        WinSendMsg( file, MM_DELETEITEM, MPFROM2SHORT( IDM_RECENT + i, FALSE ), 0 );
    WinSendMsg( file, MM_DELETEITEM, MPFROM2SHORT( IDM_RECENT_SEP, FALSE ), 0 );
    if( n_recent == 0 ) return;
    at = (SHORT)SHORT1FROMMR( WinSendMsg( file, MM_ITEMPOSITIONFROMID, MPFROM2SHORT( IDM_JOBPROPS, FALSE ), 0 ) ) + 1;
    memset( &mi, 0, sizeof( mi ) );
    mi.iPosition = at++;
    mi.afStyle = MIS_SEPARATOR;
    mi.id = IDM_RECENT_SEP;
    WinSendMsg( file, MM_INSERTITEM, MPFROMP( &mi ), NULL );
    for( i = 0; i < n_recent; i++ ) {
        snprintf( text, sizeof( text ), "~%d %s", i + 1, recent[i] );
        mi.iPosition = at++;
        mi.afStyle = MIS_TEXT | MIS_OWNERDRAW;
        mi.id = IDM_RECENT + i;
        WinSendMsg( file, MM_INSERTITEM, MPFROMP( &mi ), MPFROMP( text ) );
    }
}

/* Read the recent files from the user profile. */
static void load_recent( void )
{
    char  buf[RECENT_MAX * CCHMAXPATH];
    char *line, *next;
    ULONG len = sizeof( buf ) - 1;
    n_recent = 0;
    if( !PrfQueryProfileData( HINI_USERPROFILE, PRF_APP, PRF_RECENT, buf, &len ) ) return;
    buf[len] = '\0';
    for( line = buf; *line && n_recent < RECENT_MAX; line = next ) {
        next = strchr( line, '\n' );
        if( next ) *next++ = '\0'; else next = line + strlen( line );
        if( *line ) {
            strncpy( recent[n_recent], line, CCHMAXPATH - 1 );
            recent[n_recent++][CCHMAXPATH - 1] = '\0';
        }
    }
}

/* `name` first in the recent files (once), kept in the user profile. */
static void add_recent( const char *name )
{
    char buf[RECENT_MAX * CCHMAXPATH];
    int  i, at = n_recent < RECENT_MAX ? n_recent : RECENT_MAX - 1;
    for( i = 0; i < n_recent; i++ )
        if( stricmp( recent[i], name ) == 0 ) { at = i; break; }
    if( at == n_recent ) n_recent++;
    for( i = at; i > 0; i-- ) strcpy( recent[i], recent[i - 1] );
    strncpy( recent[0], name, CCHMAXPATH - 1 );
    recent[0][CCHMAXPATH - 1] = '\0';
    buf[0] = '\0';
    for( i = 0; i < n_recent; i++ ) {
        if( i ) strcat( buf, "\n" );
        strcat( buf, recent[i] );
    }
    PrfWriteProfileData( HINI_USERPROFILE, PRF_APP, PRF_RECENT, buf, strlen( buf ) );
    show_recent();
}

/* ---- Files ---- */

/* Read `name` into the MLE; FALSE (and a message) when it cannot. */
static BOOL load_file( const char *name )
{
    HFILE       hf;
    ULONG       action, got = 0;
    FILESTATUS3 fs;
    char       *text;
    if( DosOpen( (PSZ)name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, NULL ) != NO_ERROR ) {
        message( T( CANNOT_OPEN ), MB_OK | MB_ERROR );
        return( FALSE );
    }
    if( DosQueryFileInfo( hf, FIL_STANDARD, &fs, sizeof( fs ) ) != NO_ERROR || fs.cbFile > MAX_FILE
        || !( text = malloc( fs.cbFile + 1 ) ) ) {
        DosClose( hf );
        message( T( TOO_LARGE ), MB_OK | MB_ERROR );
        return( FALSE );
    }
    /* A failed or short read opens nothing: saving the part read would
       overwrite the whole file (code review 2026-12-04). */
    if( DosRead( hf, text, fs.cbFile, &got ) != NO_ERROR || got != fs.cbFile ) {
        DosClose( hf );
        free( text );
        message( T( CANNOT_READ ), MB_OK | MB_ERROR );
        return( FALSE );
    }
    DosClose( hf );
    text[got] = '\0';
    {
        size_t len = got, lost;
        if( !recode( &text, &len, FALSE, &lost ) ) {
            free( text );
            message( T( NOT_IN_ENCODING ), MB_OK | MB_ERROR );
            return( FALSE );
        }
        if( lost && !may_lose( lost, T( LOST_READING ) ) ) {
            free( text );
            return( FALSE );
        }
    }
    unix_lines = strchr( text, '\n' ) != NULL && strstr( text, "\r\n" ) == NULL;
    WinSetWindowText( mle, text );
    free( text );
    WinSendMsg( mle, MLM_SETSEL, 0, 0 );
    WinSendMsg( mle, MLM_SETCHANGED, MPFROMSHORT( FALSE ), 0 );
    reset_undo();
    strncpy( file_name, name, sizeof( file_name ) - 1 );
    update_title();
    add_recent( file_name );
    return( TRUE );
}

/* The CR LFs of `text` made LFs: its length then. */
static size_t drop_crs( char *text )
{
    const char *from = text;
    char       *to = text;
    for( ; *from; from++ ) if( from[0] != '\r' || from[1] != '\n' ) *to++ = *from;
    *to = '\0';
    return( (size_t)( to - text ) );
}

/* ---- Printing ---- */

#define PRINT_MARGIN 48   /* pels: half an inch at the printer's 96 dpi */

/* How many of the `len` characters at `text` fit in `width` pels on
 * `hps`, at least one (none for an empty line). */
static LONG fit_chars( HPS hps, const char *text, LONG len, LONG width )
{
    LONG lo = 1, hi = len;
    if( len <= 1 ) return( len );
    while( lo < hi ) {
        LONG   mid = lo + ( hi - lo + 1 ) / 2;
        POINTL box[TXTBOX_COUNT];
        if( GpiQueryTextBox( hps, mid, (PCH)text, TXTBOX_COUNT, box ) && box[TXTBOX_CONCAT].x <= width ) lo = mid;
        else hi = mid - 1;
    }
    return( lo );
}

/* What printing goes to: Warpine's PDF printer (ADR-0202, ADR-0238). */
#define PRINT_QUEUE  "PDF"
#define PRINT_DRIVER "PDF"

/* The job properties chosen for this session's prints, NULL before: the
 * printer's defaults. */
static PDRIVDATA job_props = NULL;

/* File > Job properties: the printer driver's dialog for the paper and
 * its orientation, beginning with what was chosen before. */
static void ask_job_properties( void )
{
    HAB hab = WinQueryAnchorBlock( frame );
    if( !job_props ) {
        LONG size = DevPostDeviceModes( hab, NULL, PRINT_DRIVER, "", NULL, DPDM_POSTJOBPROP );
        if( size <= 0 || !( job_props = calloc( 1, size ) ) ) return;
        if( DevPostDeviceModes( hab, job_props, PRINT_DRIVER, "", NULL, DPDM_QUERYJOBPROP ) != DEV_OK ) {
            free( job_props );
            job_props = NULL;
            return;
        }
    }
    DevPostDeviceModes( hab, job_props, PRINT_DRIVER, "", NULL, DPDM_POSTJOBPROP );
}

/* Print the text on Warpine's PDF printer (ADR-0202): its lines down
 * each page inside the margins, a line wider than the page broken at the
 * last character that fits, a new page when one is full; the message
 * names the file the job left in C:\SPOOL. */
static void print( void )
{
    SIZEL        sizl = { 0, 0 };
    DEVOPENSTRUC open;
    HDC          hdc;
    HPS          hps;
    FONTMETRICS  fm;
    LONG         caps[2], out = 2, len = WinQueryWindowTextLength( mle ), y, line_h, width;
    USHORT       job = 0;
    const char  *base = strrchr( file_name, '\\' ), *at, *end;
    char        *text, doc[CCHMAXPATH], done[TEXT_MAX + 32];
    BOOL         ok;
    POINTL       p;
    base = base ? base + 1 : *file_name ? file_name : T( UNTITLED );
    strncpy( doc, base, sizeof( doc ) - 1 );
    doc[sizeof( doc ) - 1] = '\0';
    text = malloc( len + 1 );
    if( !text ) return;
    WinQueryWindowText( mle, len + 1, text );
    memset( &open, 0, sizeof( open ) );
    open.pszLogAddress = PRINT_QUEUE;
    open.pszDriverName = PRINT_DRIVER;
    open.pdriv = job_props;
    hdc = DevOpenDC( WinQueryAnchorBlock( frame ), OD_QUEUED, "*", 3, (PDEVOPENDATA)&open, NULLHANDLE );
    hps = hdc != DEV_ERROR ? GpiCreatePS( WinQueryAnchorBlock( frame ), hdc, &sizl, PU_PELS | GPIA_ASSOC ) : NULLHANDLE;
    ok = hps != NULLHANDLE && DevQueryCaps( hdc, CAPS_WIDTH, 2, caps ) && GpiQueryFontMetrics( hps, sizeof( fm ), &fm )
         && DevEscape( hdc, DEVESC_STARTDOC, (LONG)strlen( doc ) + 1, (PBYTE)doc, NULL, NULL ) == DEV_OK;
    if( ok ) {
        line_h = fm.lMaxBaselineExt > 0 ? fm.lMaxBaselineExt : 16;
        width = caps[0] - 2 * PRINT_MARGIN;
        y = caps[1] - PRINT_MARGIN - fm.lMaxAscender;
        for( at = text; ok && *at; ) {
            LONG n;
            for( end = at; *end && *end != '\n' && *end != '\r'; end++ ) ;
            /* As many characters as fit, at least one: a binary search,
             * so a long line costs a few measures, not one a character. */
            n = fit_chars( hps, at, (LONG)( end - at ), width );
            if( y < PRINT_MARGIN ) {
                ok = DevEscape( hdc, DEVESC_NEWFRAME, 0, NULL, NULL, NULL ) == DEV_OK;
                y = caps[1] - PRINT_MARGIN - fm.lMaxAscender;
            }
            p.x = PRINT_MARGIN;
            p.y = y;
            if( n > 0 ) GpiCharStringAt( hps, &p, n, (PCH)at );
            y -= line_h;
            at += n;
            if( at == end ) {
                if( *at == '\r' ) at++;
                if( *at == '\n' ) at++;
            }
        }
        ok = DevEscape( hdc, ok ? DEVESC_ENDDOC : DEVESC_ABORTDOC, 0, NULL, &out, (PBYTE)&job ) == DEV_OK && ok;
    }
    if( hps ) { GpiAssociate( hps, NULLHANDLE ); GpiDestroyPS( hps ); }
    if( hdc != DEV_ERROR ) DevCloseDC( hdc );
    free( text );
    if( ok ) {
        snprintf( done, sizeof( done ), T( PRINTED ), job );
        message( done, MB_OK | MB_INFORMATION );
    } else {
        message( T( CANNOT_PRINT ), MB_OK | MB_ERROR );
    }
}

/* Write the MLE's text to `name`; FALSE (and a message) when it cannot. */
static BOOL save_file( const char *name )
{
    HFILE hf;
    ULONG action, written = 0;
    LONG  len = WinQueryWindowTextLength( mle );
    char *text = malloc( len + 1 );
    BOOL  ok;
    size_t size;
    if( !text ) return( FALSE );
    WinQueryWindowText( mle, len + 1, text );
    size = (size_t)len;
    if( unix_lines ) size = drop_crs( text );
    {
        size_t lost;
        if( !recode( &text, &size, TRUE, &lost ) ) {
            free( text );
            message( T( CANNOT_WRITE_ENCODING ), MB_OK | MB_ERROR );
            return( FALSE );
        }
        if( lost && !may_lose( lost, T( LOST_WRITING ) ) ) {
            free( text );
            return( FALSE );
        }
    }
    len = (LONG)size;
    /* Not replaced: a file replaced loses its extended attributes. */
    ok = DosOpen( (PSZ)name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                  OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL ) == NO_ERROR;
    if( ok ) {
        ok = DosWrite( hf, text, len, &written ) == NO_ERROR && written == (ULONG)len && DosSetFileSize( hf, len ) == NO_ERROR;
        DosClose( hf );
    }
    free( text );
    if( !ok ) {
        message( T( CANNOT_SAVE ), MB_OK | MB_ERROR );
        return( FALSE );
    }
    strncpy( file_name, name, sizeof( file_name ) - 1 );
    WinSendMsg( mle, MLM_SETCHANGED, MPFROMSHORT( FALSE ), 0 );
    update_title();
    add_recent( file_name );
    return( TRUE );
}

/* The standard file dialog: an Open or Save as dialog; the name chosen
 * into `name`, FALSE when cancelled. */
static BOOL ask_file( BOOL save, char *name )
{
    FILEDLG fd;
    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.fl = FDS_CENTER | ( save ? FDS_SAVEAS_DIALOG : FDS_OPEN_DIALOG );
    fd.pszTitle = (PSZ)( save ? T( SAVE_AS ) : T( TOOL_OPEN ) );
    strcpy( fd.szFullFile, *file_name ? file_name : "*.TXT" );
    if( !WinFileDlg( HWND_DESKTOP, frame, &fd ) || fd.lReturn != DID_OK ) return( FALSE );
    strncpy( name, fd.szFullFile, CCHMAXPATH - 1 );
    name[CCHMAXPATH - 1] = '\0';
    return( TRUE );
}

static BOOL save( BOOL ask )
{
    char name[CCHMAXPATH];
    if( !ask && *file_name ) return( save_file( file_name ) );
    return( ask_file( TRUE, name ) && save_file( name ) );
}

/* Changed text is saved, dropped or kept: FALSE when the user cancels. */
static BOOL may_discard( void )
{
    ULONG answer;
    if( !changed() ) return( TRUE );
    answer = WinMessageBox( HWND_DESKTOP, frame, (PSZ)T( CHANGED ), (PSZ)T( TITLE ), 0,
                            MB_YESNOCANCEL | MB_QUERY | MB_MOVEABLE );
    if( answer == MBID_YES ) return( save( FALSE ) );
    return( answer == MBID_NO );
}

/* ---- Find ---- */

/* Look for the find text after the selection; select it when found. */
/* MLM_SEARCH for find_text from `from` (MLE_SEARCHDATA's iptStart) with
 * `flags` (the case flag added as chosen); the match's start in *at, -1
 * for none. */
static BOOL search( LONG from, ULONG flags, LONG *at )
{
    MLE_SEARCHDATA sd;
    BOOL           found;
    memset( &sd, 0, sizeof( sd ) );
    sd.cb = sizeof( sd );
    sd.pchFind = find_text;
    sd.cchFind = -1;
    sd.pchReplace = replace_text;
    sd.cchReplace = -1;
    sd.iptStart = from;
    sd.iptStop = -1;
    found = (BOOL)LONGFROMMR( WinSendMsg( mle, MLM_SEARCH, MPFROMLONG( flags | ( find_case ? MLFSEARCH_CASESENSITIVE : 0 ) ),
                              MPFROMP( &sd ) ) );
    if( at ) *at = found ? sd.iptStart : -1;
    return( found );
}

/* The next match after the selection, or round the text's end, selected;
 * FALSE (and a message over `owner`) when there is none. */
static BOOL select_next( HWND owner )
{
    if( !*find_text ) return( FALSE );
    if( search( (LONG)LONGFROMMR( WinSendMsg( mle, MLM_QUERYSEL, MPFROMSHORT( MLFQS_MAXSEL ), 0 ) ), MLFSEARCH_SELECTMATCH, NULL ) )
        return( TRUE );
    WinMessageBox( HWND_DESKTOP, owner, (PSZ)T( NOT_FOUND ), (PSZ)T( TITLE ), 0,
                   MB_OK | MB_INFORMATION | MB_MOVEABLE );
    return( FALSE );
}

static void find_next( void )
{
    select_next( frame );
    WinSetFocus( HWND_DESKTOP, mle );
}

/* Whether the selection is a match of find_text (case as chosen). */
static BOOL selection_matches( void )
{
    char  sel[sizeof( find_text )];
    LONG  a = (LONG)LONGFROMMR( WinSendMsg( mle, MLM_QUERYSEL, MPFROMSHORT( MLFQS_MINSEL ), 0 ) );
    LONG  b = (LONG)LONGFROMMR( WinSendMsg( mle, MLM_QUERYSEL, MPFROMSHORT( MLFQS_MAXSEL ), 0 ) );
    LONG  at;
    if( !*find_text || b - a != (LONG)strlen( find_text ) || b - a >= (LONG)sizeof( sel ) ) return( FALSE );
    /* A match found from the selection's start begins there. */
    return( search( a, 0, &at ) && at == a && WinSendMsg( mle, MLM_QUERYSELTEXT, MPFROMP( sel ), 0 ) != 0 );
}

/* Replace: the selected match becomes replace_text, then the next match is
 * selected. */
static void replace_one( HWND owner )
{
    if( selection_matches() ) WinSendMsg( mle, MLM_INSERT, MPFROMP( replace_text ), 0 );
    select_next( owner );
}

/* Replace all: every match from the start, through MLFSEARCH_CHANGEALL (one
 * change, taken back by one Undo); how many, in a message over `owner`. */
static void replace_all( HWND owner )
{
    char  text[TEXT_MAX + 32];
    LONG  from = 0, at, n = 0, step = (LONG)strlen( find_text );
    if( !*find_text ) return;
    /* From the text's end the search goes on at its beginning (MLM_SEARCH):
     * a match before `from` has been counted. */
    while( search( from, 0, &at ) && at >= from ) {
        n++;
        from = at + step;
    }
    if( n > 0 ) search( 0, MLFSEARCH_CHANGEALL, NULL );
    if( n == 0 ) strcpy( text, T( NOT_FOUND ) );
    else snprintf( text, sizeof( text ), T( REPLACED ), (long)n );
    WinMessageBox( HWND_DESKTOP, owner, (PSZ)text, (PSZ)T( TITLE ), 0, MB_OK | MB_INFORMATION | MB_MOVEABLE );
}

/* The Replace dialog's fields into find_text, replace_text, find_case. */
static void read_replace_fields( HWND hwnd )
{
    WinQueryDlgItemText( hwnd, IDD_REPL_FIND, sizeof( find_text ), find_text );
    WinQueryDlgItemText( hwnd, IDD_REPL_WITH, sizeof( replace_text ), replace_text );
    find_case = (BOOL)LONGFROMMR( WinSendDlgItemMsg( hwnd, IDD_REPL_CASE, BM_QUERYCHECK, 0, 0 ) );
}

static MRESULT EXPENTRY ReplaceDlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        WinSetDlgItemText( hwnd, IDD_REPL_FIND, find_text );
        WinSetDlgItemText( hwnd, IDD_REPL_WITH, replace_text );
        WinSendDlgItemMsg( hwnd, IDD_REPL_CASE, BM_SETCHECK, MPFROMSHORT( find_case ), 0 );
        WinSetFocus( HWND_DESKTOP, WinWindowFromID( hwnd, IDD_REPL_FIND ) );
        return( (MRESULT)TRUE );
    case WM_COMMAND:
        switch( SHORT1FROMMP( mp1 ) ) {
        case IDD_REPL_NEXT: read_replace_fields( hwnd ); select_next( hwnd ); return( 0 );
        case IDD_REPL_ONE:  read_replace_fields( hwnd ); replace_one( hwnd ); return( 0 );
        case IDD_REPL_ALL:  read_replace_fields( hwnd ); replace_all( hwnd ); return( 0 );
        }
        read_replace_fields( hwnd );
        WinDismissDlg( hwnd, SHORT1FROMMP( mp1 ) );
        return( 0 );
    }
    return( WinDefDlgProc( hwnd, msg, mp1, mp2 ) );
}

static MRESULT EXPENTRY FindDlgProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        WinSetDlgItemText( hwnd, IDD_FIND_TEXT, find_text );
        WinSendDlgItemMsg( hwnd, IDD_FIND_CASE, BM_SETCHECK, MPFROMSHORT( find_case ), 0 );
        WinSetFocus( HWND_DESKTOP, WinWindowFromID( hwnd, IDD_FIND_TEXT ) );
        return( (MRESULT)TRUE );
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == DID_OK ) {
            WinQueryDlgItemText( hwnd, IDD_FIND_TEXT, sizeof( find_text ), find_text );
            find_case = (BOOL)LONGFROMMR( WinSendDlgItemMsg( hwnd, IDD_FIND_CASE, BM_QUERYCHECK, 0, 0 ) );
        }
        WinDismissDlg( hwnd, SHORT1FROMMP( mp1 ) );
        return( 0 );
    }
    return( WinDefDlgProc( hwnd, msg, mp1, mp2 ) );
}

/* ---- Options ---- */

static void toggle_wrap( void )
{
    HWND menu = WinWindowFromID( frame, FID_MENU );
    BOOL wrap = !(BOOL)LONGFROMMR( WinSendMsg( mle, MLM_QUERYWRAP, 0, 0 ) );
    WinSendMsg( mle, MLM_SETWRAP, MPFROMSHORT( wrap ), 0 );
    WinCheckMenuItem( menu, IDM_WRAP, wrap );
}

static void choose_font( void )
{
    FONTDLG fd;
    char    family[FACESIZE] = "IBM Plex Mono";
    char    pres[FACESIZE + 16];
    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.hpsScreen = WinGetPS( mle );
    fd.pszFamilyname = family;
    fd.usFamilyBufLen = sizeof( family );
    fd.fxPointSize = MAKEFIXED( 10, 0 );
    fd.fl = FNTS_CENTER;
    fd.clrFore = CLR_BLACK;
    fd.clrBack = CLR_WHITE;
    WinFontDlg( HWND_DESKTOP, frame, &fd );
    WinReleasePS( fd.hpsScreen );
    if( fd.lReturn != DID_OK ) return;
    snprintf( pres, sizeof( pres ), "%d.%s", (int)FIXEDINT( fd.fxPointSize ), fd.fAttrs.szFacename );
    WinSetPresParam( mle, PP_FONTNAMESIZE, strlen( pres ) + 1, pres );
}

/* ---- The client ---- */

static void command( USHORT id )
{
    char name[CCHMAXPATH];
    /* The recent files and the encodings, by their ranges of IDs. */
    if( id >= IDM_RECENT && id < IDM_RECENT + RECENT_MAX ) {
        if( id - IDM_RECENT < n_recent && may_discard() ) {
            strcpy( name, recent[id - IDM_RECENT] );
            load_file( name );
        }
        return;
    }
    if( id >= IDM_ENC_FIRST && id <= IDM_ENC_LAST ) {
        choose_encoding( id - IDM_ENC_FIRST );
        return;
    }
    switch( id ) {
    case IDM_NEW:
        if( !may_discard() ) return;
        WinSetWindowText( mle, "" );
        unix_lines = FALSE;
        WinSendMsg( mle, MLM_SETCHANGED, MPFROMSHORT( FALSE ), 0 );
        reset_undo();
        file_name[0] = '\0';
        update_title();
        break;
    case IDM_OPEN:
        if( may_discard() && ask_file( FALSE, name ) ) load_file( name );
        break;
    case IDM_SAVE:   save( FALSE ); break;
    case IDM_SAVEAS: save( TRUE ); break;
    case IDM_PRINT:  print(); break;
    case IDM_JOBPROPS: ask_job_properties(); break;
    case IDM_EXIT:   WinPostMsg( frame, WM_CLOSE, 0, 0 ); break;
    case IDM_UNDO:   undo( FALSE ); break;
    case IDM_REDO:   undo( TRUE ); break;
    case IDM_CUT:    WinSendMsg( mle, MLM_CUT, 0, 0 ); break;
    case IDM_COPY:   WinSendMsg( mle, MLM_COPY, 0, 0 ); break;
    case IDM_PASTE:  WinSendMsg( mle, MLM_PASTE, 0, 0 ); break;
    case IDM_DELETE: WinSendMsg( mle, MLM_CLEAR, 0, 0 ); break;
    case IDM_SELECTALL:
        WinSendMsg( mle, MLM_SETSEL, 0, MPFROMLONG( (LONG)LONGFROMMR( WinSendMsg( mle, MLM_QUERYTEXTLENGTH, 0, 0 ) ) ) );
        break;
    case IDM_FIND:
        if( WinDlgBox( HWND_DESKTOP, frame, FindDlgProc, NULLHANDLE, ID_FIND, NULL ) == DID_OK ) find_next();
        break;
    case IDM_FINDNEXT: find_next(); break;
    case IDM_REPLACE:
        WinDlgBox( HWND_DESKTOP, frame, ReplaceDlgProc, NULLHANDLE, ID_REPLACE, NULL );
        WinSetFocus( HWND_DESKTOP, mle );
        break;
    case IDM_WRAP:   toggle_wrap(); break;
    case IDM_FONT:   choose_font(); break;
    case IDM_TOOLBAR: toggle_toolbar(); break;
    case IDM_HELPGENERAL: show_help( HM_DISPLAY_HELP, PANEL_GENERAL ); break;
    case IDM_HELPKEYS:    show_help( HM_DISPLAY_HELP, PANEL_KEYS ); break;
    case IDM_HELPINDEX:   show_help( HM_HELP_INDEX, 0 ); break;
    case IDM_ABOUT:
        message( T( ABOUT ), MB_OK | MB_INFORMATION );
        break;
    }
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_SIZE:
        layout( SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ) );
        return( 0 );
    case WM_PAINT: {
        /* The toolbar's strip (the text covers the rest), a line below it. */
        RECTL r, line;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        if( toolbar_shown ) {
            line = r;
            r.yBottom = r.yTop - TOOLBAR_H;
            WinFillRect( hps, &r, SYSCLR_BUTTONMIDDLE );
            line.yBottom = r.yBottom;
            line.yTop = r.yBottom + 1;
            WinFillRect( hps, &line, SYSCLR_BUTTONDARK );
        }
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_SETFOCUS:
        if( SHORT1FROMMP( mp2 ) ) WinPostMsg( hwnd, WM_USER, 0, 0 );
        return( 0 );
    case WM_USER:
        WinSetFocus( HWND_DESKTOP, mle );
        return( 0 );

    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_CHANGE ) {
            update_title();
            update_undo();
        }
        return( 0 );
    case WM_COMMAND:
        command( SHORT1FROMMP( mp1 ) );
        return( 0 );
    case WM_MEASUREITEM:
        return( measure_menu_item( (POWNERITEM)mp2 ) );
    case WM_DRAWITEM:
        return( draw_menu_item( (POWNERITEM)mp2 ) );
    case WM_CLOSE:
        if( may_discard() ) WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return( 0 );
    case WM_ERASEBACKGROUND:
        return( (MRESULT)TRUE );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( int argc, char **argv )
{
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_STANDARD & ~FCF_ICON;
    RECTL r;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, CLIENT_CLASS, ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, CLIENT_CLASS, (PSZ)T( TITLE ), 0, NULLHANDLE, ID_MAIN, &client );
    if( !frame ) return( 1 );
    /* Its icon, from Warpine's icon library (ADR-0164). */
    {
        HPOINTER icon = WrpLoadIcon( (PCSZ)"accessories-text-editor", 0 );
        if( icon ) WinSendMsg( frame, WM_SETICON, MPFROMLONG( icon ), 0 );
    }
    WinQueryWindowRect( client, &r );
    mle = WinCreateWindow( client, WC_MLE, "", WS_VISIBLE | MLS_VSCROLL | MLS_HSCROLL, 0, 0, r.xRight, r.yTop,
                           client, HWND_TOP, ID_MLE, NULL, NULL );
    WinSendMsg( mle, MLM_SETTEXTLIMIT, MPFROMLONG( 0 ), 0 );
    WinSendMsg( mle, MLM_WRPSETUNDOLEVELS, MPFROMLONG( UNDO_LEVELS ), 0 );
    create_toolbar();
    {
        size_t i;
        for( i = 0; i < N_MENU_PICS; i++ )
            menu_icons[i] = menu_pics[i].icon ? WrpLoadIcon( (PCSZ)menu_pics[i].icon, 16 ) : NULLHANDLE;
    }
    {
        ULONG len = sizeof( toolbar_shown );
        if( !PrfQueryProfileData( HINI_USERPROFILE, PRF_APP, PRF_TOOLBAR, &toolbar_shown, &len )
            || len != sizeof( toolbar_shown ) ) toolbar_shown = TRUE;
        toolbar_shown = toolbar_shown != FALSE;
        WinCheckMenuItem( WinWindowFromID( frame, FID_MENU ), IDM_TOOLBAR, toolbar_shown );
    }
    update_undo();
    create_help( hab );
    {
        ULONG len = sizeof( encoding );
        if( !PrfQueryProfileData( HINI_USERPROFILE, PRF_APP, PRF_ENCODING, &encoding, &len )
            || len != sizeof( encoding ) || encoding >= N_ENCODINGS ) encoding = 0;
    }
    check_encoding();
    load_recent();
    show_recent();
    if( argc > 1 ) load_file( argv[1] );
    else update_title();
    WinSetWindowPos( frame, HWND_TOP, 60, 60, 560, 400, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinSetFocus( HWND_DESKTOP, mle );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    if( help ) WinDestroyHelpInstance( help );
    WinDestroyWindow( frame );
    {
        size_t i;
        for( i = 0; i < N_TOOLS; i++ ) if( tool_icons[i] ) WinDestroyPointer( tool_icons[i] );
        for( i = 0; i < N_MENU_PICS; i++ ) if( menu_icons[i] ) WinDestroyPointer( menu_icons[i] );
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}
