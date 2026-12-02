/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wppgm.c - WPProgram and M_WPProgram (ADR-0129 addendum): a program
 * object, kept in the user profile by WPAbstract. The code is Warpine's
 * own, from the Workplace Shell Programming Reference's descriptions.
 *
 * - Setup keys: EXENAME, PARAMETERS, STARTUPDIR, PROGTYPE (PM,
 *   WINDOWABLEVIO, FULLSCREEN; the DOS and WIN-OS/2 types are kept as the
 *   default type, which Warpine cannot start), MINIMIZED, MAXIMIZED,
 *   NOAUTOCLOSE, SET (each one variable), ASSOCFILTER, ASSOCTYPE.
 * - Opening it (OPEN_RUNNING, its default view) starts the program with
 *   WinStartApp; the running program is a USAGE_OPENVIEW item whose
 *   handle is the HAPP, taken off when WM_APPTERMINATENOTIFY comes (to an
 *   object window of the program object's) or when wpClose ends it
 *   (WinTerminateApp). Opening it again starts another copy.
 * - Its settings notebook has the Program page (ADR-0144, wpsettings.c)
 *   above WPObject's.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <string.h>
#include "wppgm.ih"
#include "wpsint.h"

/* WPProgram's saved values: class "WPProgram", these keys. */
#define PGM_CLASS        "WPProgram"
#define PGM_KEY_TYPE     1
#define PGM_KEY_FLAGS    2
#define PGM_KEY_EXE      3
#define PGM_KEY_PARAMS   4
#define PGM_KEY_DIR      5
#define PGM_KEY_ENV      6
#define PGM_KEY_FILTER   7
#define PGM_KEY_ASSOC    8

/* startFlags: the window's state at start, and NOAUTOCLOSE. */
#define PGM_MINIMIZED    0x0001
#define PGM_MAXIMIZED    0x0002
#define PGM_NOAUTOCLOSE  0x0004

/* The longest value read for one setup key, and the largest environment. */
#define PGM_VALUE_MAX    1024
#define PGM_ENV_MAX      8192

#define PGM_NOTIFY_CLASS "WrpProgramNotify"

static char *dup_string( const char *s )
{
    size_t n;
    char  *c;
    if( !s ) return( 0 );
    n = strlen( s ) + 1;
    if( ( c = (char *)SOMMalloc( n ) ) ) memcpy( c, s, n );
    return( c );
}

/* *field becomes a copy of s (NULL or "" clears it). */
static BOOL set_string( PSZ *field, const char *s )
{
    char *c = 0;
    if( s && *s && !( c = dup_string( s ) ) ) return( FALSE );
    if( *field ) SOMFree( *field );
    *field = c;
    return( TRUE );
}

/* The environment block (NAME=value\0 ... \0) becomes a copy of env. */
static BOOL set_env( WPProgramData *somThis, const char *env )
{
    ULONG n = 0;
    char *c = 0;
    if( env && *env ) {
        while( env[n] && n < PGM_ENV_MAX ) n += (ULONG)strlen( env + n ) + 1;
        if( n >= PGM_ENV_MAX || !( c = (char *)SOMMalloc( n + 1 ) ) ) return( FALSE );
        memcpy( c, env, n );
        c[n] = '\0';
    }
    if( _env ) SOMFree( _env );
    _env = c;
    _envSize = c ? n + 1 : 0;
    return( TRUE );
}

/* NAME=value added to the environment, replacing NAME's earlier value. */
static BOOL add_env( WPProgramData *somThis, const char *item )
{
    const char *eq = strchr( item, '=' );
    char        block[PGM_ENV_MAX];
    ULONG       n = 0, at;
    const char *old = (const char *)_env;
    if( !eq || eq == item ) return( FALSE );
    for( at = 0; old && old[at]; at += (ULONG)strlen( old + at ) + 1 ) {
        size_t len = strlen( old + at );
        if( strncmp( old + at, item, (size_t)( eq - item + 1 ) ) == 0 ) continue;
        if( n + len + 1 >= sizeof( block ) ) return( FALSE );
        memcpy( block + n, old + at, len + 1 );
        n += (ULONG)len + 1;
    }
    if( n + strlen( item ) + 2 > sizeof( block ) ) return( FALSE );
    strcpy( block + n, item );
    n += (ULONG)strlen( item ) + 1;
    block[n] = '\0';
    return( set_env( somThis, block ) );
}

static const struct { const char *name; ULONG progc; } prog_types[] = {
    { "PM", PROG_PM }, { "WINDOWABLEVIO", PROG_WINDOWABLEVIO }, { "FULLSCREEN", PROG_FULLSCREEN },
};

/* A key's value, case-insensitive; FALSE when the string lacks it. */
static BOOL value( WPProgram *somSelf, PSZ setup, const char *key, char *buf )
{
    ULONG cb = PGM_VALUE_MAX;
    return( _wpScanSetupString( somSelf, setup, (PSZ)key, buf, &cb ) );
}

static int same( const char *a, const char *b )
{
    for( ; *a && *b; a++, b++ ) {
        char x = *a, y = *b;
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 32 );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 32 );
        if( x != y ) return( 0 );
    }
    return( *a == *b );
}

static void flag( WPProgramData *somThis, WPProgram *somSelf, PSZ setup, const char *key, ULONG bit )
{
    char v[PGM_VALUE_MAX];
    if( !value( somSelf, setup, key, v ) ) return;
    if( same( v, "YES" ) ) _startFlags |= bit;
    else if( same( v, "NO" ) ) _startFlags &= ~bit;
}

/* Every SET=NAME=value item of the setup string, in order (a ^; is a
 * semicolon in a value). */
static void set_items( WPProgramData *somThis, const char *setup )
{
    while( *setup ) {
        char        item[PGM_VALUE_MAX];
        size_t      n = 0;
        const char *p = setup;
        while( *p && *p != ';' && n + 1 < sizeof( item ) ) {
            if( *p == '^' && p[1] == ';' ) p++;
            item[n++] = *p++;
        }
        item[n] = '\0';
        while( *p && *p != ';' ) p++;
        if( *p == ';' ) p++;
        if( n > 4 && ( item[0] | 32 ) == 's' && ( item[1] | 32 ) == 'e' && ( item[2] | 32 ) == 't' && item[3] == '=' ) {
            add_env( somThis, item + 4 );
        }
        setup = p;
    }
}

SOM_Scope BOOL SOMLINK wppg_wpSetup( WPProgram *somSelf, PSZ pszSetupString )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    char           v[PGM_VALUE_MAX];
    size_t         i;
    if( !WPProgram_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( value( somSelf, pszSetupString, "EXENAME", v ) ) set_string( &_exe, v );
    if( value( somSelf, pszSetupString, "PARAMETERS", v ) ) set_string( &_params, v );
    if( value( somSelf, pszSetupString, "STARTUPDIR", v ) ) set_string( &_startDir, v );
    if( value( somSelf, pszSetupString, "ASSOCFILTER", v ) ) set_string( &_assocFilter, v );
    if( value( somSelf, pszSetupString, "ASSOCTYPE", v ) ) set_string( &_assocType, v );
    if( value( somSelf, pszSetupString, "PROGTYPE", v ) ) {
        _progc = PROG_DEFAULT;
        for( i = 0; i < sizeof( prog_types ) / sizeof( prog_types[0] ); i++ ) {
            if( same( v, prog_types[i].name ) ) _progc = prog_types[i].progc;
        }
    }
    flag( somThis, somSelf, pszSetupString, "MINIMIZED", PGM_MINIMIZED );
    flag( somThis, somSelf, pszSetupString, "MAXIMIZED", PGM_MAXIMIZED );
    flag( somThis, somSelf, pszSetupString, "NOAUTOCLOSE", PGM_NOAUTOCLOSE );
    if( pszSetupString ) set_items( somThis, pszSetupString );
    return( TRUE );
}

/* ---- Program details ---- */

static ULONG len0( const char *s ) { return( s ? (ULONG)strlen( s ) + 1 : 0 ); }

SOM_Scope BOOL SOMLINK wppg_wpQueryProgDetails( WPProgram *somSelf, PPROGDETAILS pProgDetails, PULONG pulSize )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    PSZ            title = _wpQueryTitle( somSelf );
    ULONG          need = sizeof( PROGDETAILS ) + len0( title ) + len0( _exe ) + len0( _params ) + len0( _startDir )
                          + _envSize;
    char          *p;
    if( !pulSize ) return( FALSE );
    if( !pProgDetails || *pulSize < need ) {
        *pulSize = need;
        return( pProgDetails == NULL );
    }
    memset( pProgDetails, 0, sizeof( PROGDETAILS ) );
    pProgDetails->Length = sizeof( PROGDETAILS );
    pProgDetails->progt.progc = _progc;
    pProgDetails->progt.fbVisible = SHE_VISIBLE;
    p = (char *)( pProgDetails + 1 );
#define PUT( field, s ) do { if( s ) { pProgDetails->field = p; strcpy( p, s ); p += strlen( s ) + 1; } } while( 0 )
    PUT( pszTitle, title );
    PUT( pszExecutable, _exe );
    PUT( pszParameters, _params );
    PUT( pszStartupDir, _startDir );
#undef PUT
    if( _env ) {
        pProgDetails->pszEnvironment = p;
        memcpy( p, _env, _envSize );
    }
    *pulSize = need;
    return( TRUE );
}

SOM_Scope BOOL SOMLINK wppg_wpSetProgDetails( WPProgram *somSelf, PPROGDETAILS pProgDetails )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    if( !pProgDetails ) return( FALSE );
    if( pProgDetails->pszTitle && *pProgDetails->pszTitle && !_wpSetTitle( somSelf, pProgDetails->pszTitle ) ) return( FALSE );
    _progc = pProgDetails->progt.progc;
    if( !set_string( &_exe, pProgDetails->pszExecutable ) || !set_string( &_params, pProgDetails->pszParameters )
        || !set_string( &_startDir, pProgDetails->pszStartupDir ) || !set_env( somThis, pProgDetails->pszEnvironment ) )
        return( FALSE );
    return( _wpSaveDeferred( somSelf ) );
}

SOM_Scope PSZ SOMLINK wppg_wpQueryAssociationFilter( WPProgram *somSelf )
{
    return( WPProgramGetData( somSelf )->assocFilter );
}

SOM_Scope BOOL SOMLINK wppg_wpSetAssociationFilter( WPProgram *somSelf, PSZ pszFilter )
{
    return( set_string( &WPProgramGetData( somSelf )->assocFilter, pszFilter ) && _wpSaveDeferred( somSelf ) );
}

SOM_Scope PSZ SOMLINK wppg_wpQueryAssociationType( WPProgram *somSelf )
{
    return( WPProgramGetData( somSelf )->assocType );
}

SOM_Scope BOOL SOMLINK wppg_wpSetAssociationType( WPProgram *somSelf, PSZ pszType )
{
    return( set_string( &WPProgramGetData( somSelf )->assocType, pszType ) && _wpSaveDeferred( somSelf ) );
}

/* ---- Saving ---- */

static void save_string( WPProgram *somSelf, ULONG key, PSZ s )
{
    _wpSaveString( somSelf, PGM_CLASS, key, s ? s : (PSZ)"" );
}

SOM_Scope BOOL SOMLINK wppg_wpSaveState( WPProgram *somSelf )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    if( !WPProgram_parent_WPAbstract_wpSaveState( somSelf ) ) return( FALSE );
    _wpSaveLong( somSelf, PGM_CLASS, PGM_KEY_TYPE, _progc );
    _wpSaveLong( somSelf, PGM_CLASS, PGM_KEY_FLAGS, _startFlags );
    save_string( somSelf, PGM_KEY_EXE, _exe );
    save_string( somSelf, PGM_KEY_PARAMS, _params );
    save_string( somSelf, PGM_KEY_DIR, _startDir );
    save_string( somSelf, PGM_KEY_FILTER, _assocFilter );
    save_string( somSelf, PGM_KEY_ASSOC, _assocType );
    return( _wpSaveData( somSelf, PGM_CLASS, PGM_KEY_ENV, (PBYTE)( _env ? _env : (PVOID)"" ), _env ? _envSize : 1 ) );
}

static void restore_string( WPProgram *somSelf, ULONG key, PSZ *field )
{
    char  v[PGM_VALUE_MAX];
    ULONG cb = sizeof( v );
    if( _wpRestoreString( somSelf, PGM_CLASS, key, v, &cb ) ) set_string( field, v );
}

SOM_Scope BOOL SOMLINK wppg_wpRestoreState( WPProgram *somSelf, ULONG ulReserved )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    char           env[PGM_ENV_MAX];
    ULONG          v, cb = sizeof( env );
    if( !WPProgram_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreLong( somSelf, PGM_CLASS, PGM_KEY_TYPE, &v ) ) _progc = v;
    if( _wpRestoreLong( somSelf, PGM_CLASS, PGM_KEY_FLAGS, &v ) ) _startFlags = v;
    restore_string( somSelf, PGM_KEY_EXE, &_exe );
    restore_string( somSelf, PGM_KEY_PARAMS, &_params );
    restore_string( somSelf, PGM_KEY_DIR, &_startDir );
    restore_string( somSelf, PGM_KEY_FILTER, &_assocFilter );
    restore_string( somSelf, PGM_KEY_ASSOC, &_assocType );
    if( _wpRestoreData( somSelf, PGM_CLASS, PGM_KEY_ENV, (PBYTE)env, &cb ) && cb ) {
        env[cb - 1] = '\0';
        set_env( somThis, env );
    }
    return( TRUE );
}

/* ---- Running ---- */

/* The running program happ's item, or NULL. */
static PUSEITEM running( WPProgram *somSelf, HAPP happ )
{
    PUSEITEM u = NULL;
    while( ( u = _wpFindUseItem( somSelf, USAGE_OPENVIEW, u ) ) != NULL ) {
        PVIEWITEM v = (PVIEWITEM)( u + 1 );
        if( v->view == OPEN_RUNNING && ( !happ || (HAPP)v->handle == happ ) ) return( u );
    }
    return( NULL );
}

static void forget_running( WPProgram *somSelf, PUSEITEM u )
{
    _wpDeleteFromObjUseList( somSelf, u );
    _wpFreeMem( somSelf, (PBYTE)u );
}

/* The program object's object window: a program it started ended. */
static MRESULT EXPENTRY notify_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_APPTERMINATENOTIFY ) {
        WPProgram *obj = (WPProgram *)WinQueryWindowULong( hwnd, 0 );
        PUSEITEM   u = obj ? running( obj, (HAPP)mp1 ) : NULL;
        if( u ) forget_running( obj, u );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

SOM_Scope HWND SOMLINK wppg_wpOpen( WPProgram *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    PROGDETAILS    pd;
    HAPP           happ;
    PUSEITEM       u;
    PVIEWITEM      v;
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_RUNNING ) return( WPProgram_parent_WPAbstract_wpOpen( somSelf, hwndCnr, ulView, param ) );
    if( !_exe ) return( NULLHANDLE );
    if( !_notify ) {
        WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), PGM_NOTIFY_CLASS, notify_proc, 0, sizeof( ULONG ) );
        _notify = WinCreateWindow( HWND_OBJECT, PGM_NOTIFY_CLASS, "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
        if( !_notify ) return( NULLHANDLE );
        WinSetWindowULong( _notify, 0, (ULONG)somSelf );
    }
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = _progc;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszTitle = _wpQueryTitle( somSelf );
    pd.pszExecutable = _exe;
    pd.pszParameters = _params;
    pd.pszStartupDir = _startDir;
    pd.pszEnvironment = (PSZ)_env;
    u = (PUSEITEM)_wpAllocMem( somSelf, sizeof( USEITEM ) + sizeof( VIEWITEM ), NULL );
    if( !u ) return( NULLHANDLE );
    happ = WinStartApp( _notify, &pd, NULL, NULL, SAF_INSTALLEDCMDLINE
                        | ( _startFlags & PGM_MINIMIZED ? SAF_MINIMIZED : 0 ) | ( _startFlags & PGM_MAXIMIZED ? SAF_MAXIMIZED : 0 ) );
    if( !happ ) { _wpFreeMem( somSelf, (PBYTE)u ); return( NULLHANDLE ); }
    memset( u, 0, sizeof( USEITEM ) + sizeof( VIEWITEM ) );
    u->type = USAGE_OPENVIEW;
    v = (PVIEWITEM)( u + 1 );
    v->view = OPEN_RUNNING;
    v->handle = happ;
    _wpAddToObjUseList( somSelf, u );
    return( (HWND)happ );
}

/* A running program is no window to switch to: another copy starts. */
SOM_Scope BOOL SOMLINK wppg_wpSwitchTo( WPProgram *somSelf, ULONG View )
{
    if( View == OPEN_RUNNING ) return( FALSE );
    return( WPProgram_parent_WPAbstract_wpSwitchTo( somSelf, View ) );
}

/* The running programs ended (WinTerminateApp), then the other views. */
SOM_Scope BOOL SOMLINK wppg_wpClose( WPProgram *somSelf )
{
    PUSEITEM u;
    while( ( u = running( somSelf, 0 ) ) != NULL ) {
        WinTerminateApp( (HAPP)( (PVIEWITEM)( u + 1 ) )->handle );
        forget_running( somSelf, u );
    }
    return( WPProgram_parent_WPAbstract_wpClose( somSelf ) );
}

SOM_Scope void SOMLINK wppg_wpUnInitData( WPProgram *somSelf )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    if( _notify ) WinDestroyWindow( _notify );
    _notify = 0;
    set_string( &_exe, 0 );
    set_string( &_params, 0 );
    set_string( &_startDir, 0 );
    set_string( &_assocFilter, 0 );
    set_string( &_assocType, 0 );
    set_env( somThis, 0 );
    WPProgram_parent_WPAbstract_wpUnInitData( somSelf );
}

/* ---- Settings (ADR-0144) ---- */

/* WPObject's pages, then the Program page above them. */
SOM_Scope BOOL SOMLINK wppg_wpAddSettingsPages( WPProgram *somSelf, HWND hwndNotebook )
{
    BOOL ok = WPProgram_parent_WPAbstract_wpAddSettingsPages( somSelf, hwndNotebook );
    return( _wpAddProgramPage( somSelf, hwndNotebook ) != 0 && ok );
}

SOM_Scope ULONG SOMLINK wppg_wpAddProgramPage( WPProgram *somSelf, HWND hwndNotebook )
{
    return( wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_PROGRAM ) );
}

/* ---- M_WPProgram ---- */

SOM_Scope PSZ SOMLINK wppgM_wpclsQueryTitle( M_WPProgram *somSelf )
{
    (void)somSelf;
    return( "Program" );
}

SOM_Scope ULONG SOMLINK wppgM_wpclsQueryDefaultView( M_WPProgram *somSelf )
{
    (void)somSelf;
    return( OPEN_RUNNING );
}

SOM_Scope HPOINTER SOMLINK wppgM_wpclsQueryIcon( M_WPProgram *somSelf )
{
    (void)somSelf;
    return( WinQuerySysPointer( HWND_DESKTOP, SPTR_PROGRAM, FALSE ) );
}

/* The help panel of programs in Warpine's WPHELP.HLP (ADR-0143). */
SOM_Scope ULONG SOMLINK wppgM_wpclsQueryDefaultHelp( M_WPProgram *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_PROGRAM, HelpPanelId, HelpLibrary ) );
}
