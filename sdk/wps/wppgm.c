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
 * - A file system object dropped on it (wpDragOver / wpDrop) starts the
 *   program with the file's fully qualified name: in place of each "%*"
 *   of the parameters, else after them, quoted when it holds a space
 *   (Warpine's reading of the OS/2 program settings' "%*"; unverified).
 *   Each dropped file starts a copy of its own.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stddef.h>
#include <string.h>
#include "wppgm.ih"
#include "wpfsys.h"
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

/* The longest parameters a dropped file's name is put into. */
#define PGM_PARAMS_MAX   ( 2 * CCHMAXPATH + PGM_VALUE_MAX )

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

/* Every SET NAME=value item of the setup string (the Workplace Shell
 * reference's form; SET=NAME=value too), in order (a ^; is a
 * semicolon in a value). */
static void set_items( WPProgramData *somThis, const char *setup )
{
    UCHAR lead[WRP_WPS_LEAD_BYTES];
    wrp_wps_lead_bytes( 0, lead );
    while( *setup ) {
        char        item[PGM_VALUE_MAX];
        size_t      n = 0;
        const char *p = setup;
        ULONG       k;
        while( *p && *p != ';' ) {
            if( *p == '^' && p[1] == ';' ) p++;
            for( k = wrp_wps_setup_char( p, lead ); k > 0; k-- ) {
                if( n + 1 < sizeof( item ) ) item[n++] = *p;
                p++;
            }
        }
        item[n] = '\0';
        if( *p == ';' ) p++;
        if( n > 4 && ( item[0] | 32 ) == 's' && ( item[1] | 32 ) == 'e' && ( item[2] | 32 ) == 't' && ( item[3] == ' ' || item[3] == '=' ) ) {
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
    /* Its start state (MINIMIZED / MAXIMIZED), as WinStartApp takes it. */
    if( _startFlags & PGM_MINIMIZED ) pProgDetails->swpInitial.fl = SWP_MINIMIZE;
    else if( _startFlags & PGM_MAXIMIZED ) pProgDetails->swpInitial.fl = SWP_MAXIMIZE;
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
    if( !set_string( &_exe, pProgDetails->pszExecutable ) || !set_string( &_params, pProgDetails->pszParameters )
        || !set_string( &_startDir, pProgDetails->pszStartupDir ) || !set_env( somThis, pProgDetails->pszEnvironment ) )
        return( FALSE );
    /* After the strings, so a failing one changes neither; the start state
     * only from a structure long enough to hold swpInitial. */
    _progc = pProgDetails->progt.progc;
    if( pProgDetails->Length >= offsetof( PROGDETAILS, swpInitial ) + sizeof( SWP ) ) {
        _startFlags &= ~( PGM_MINIMIZED | PGM_MAXIMIZED );
        if( pProgDetails->swpInitial.fl & SWP_MINIMIZE ) _startFlags |= PGM_MINIMIZED;
        else if( pProgDetails->swpInitial.fl & SWP_MAXIMIZE ) _startFlags |= PGM_MAXIMIZED;
    }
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
    char *v;
    ULONG cb = 0;
    /* As long as it was saved: wpSetProgDetails takes any length. */
    if( !_wpRestoreString( somSelf, PGM_CLASS, key, NULL, &cb ) || !cb || !( v = (char *)SOMMalloc( cb ) ) ) return;
    if( _wpRestoreString( somSelf, PGM_CLASS, key, v, &cb ) ) set_string( field, v );
    SOMFree( v );
}

SOM_Scope BOOL SOMLINK wppg_wpRestoreState( WPProgram *somSelf, ULONG ulReserved )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    char           env[PGM_ENV_MAX + 2];
    ULONG          v, cb = PGM_ENV_MAX;
    if( !WPProgram_parent_WPAbstract_wpRestoreState( somSelf, ulReserved ) ) return( FALSE );
    if( _wpRestoreLong( somSelf, PGM_CLASS, PGM_KEY_TYPE, &v ) ) _progc = v;
    if( _wpRestoreLong( somSelf, PGM_CLASS, PGM_KEY_FLAGS, &v ) ) _startFlags = v;
    restore_string( somSelf, PGM_KEY_EXE, &_exe );
    restore_string( somSelf, PGM_KEY_PARAMS, &_params );
    restore_string( somSelf, PGM_KEY_DIR, &_startDir );
    restore_string( somSelf, PGM_KEY_FILTER, &_assocFilter );
    restore_string( somSelf, PGM_KEY_ASSOC, &_assocType );
    if( _wpRestoreData( somSelf, PGM_CLASS, PGM_KEY_ENV, (PBYTE)env, &cb ) && cb ) {
        /* Its end is there whatever the record says. */
        env[cb] = env[cb + 1] = '\0';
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
        WPProgram *obj = (WPProgram *)WinQueryWindowPtr( hwnd, 0 );
        PUSEITEM   u = obj ? running( obj, (HAPP)LONGFROMMP( mp1 ) ) : NULL;
        if( u ) forget_running( obj, u );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The package a program inside one is named through (ADR-0170 addendum:
 * X.WAP\BIN\TOOL.EXE), into `pkg` (CCHMAXPATH); FALSE for another name. */
static BOOL package_of( const char *exe, char *pkg )
{
    const char *p;
    for( p = exe; ( p = strchr( p, '\\' ) ) != NULL; p++ ) {
        size_t n = (size_t)( p - exe );
        if( n >= 4 && n < CCHMAXPATH && strnicmp( p - 4, ".WAP", 4 ) == 0 ) {
            memcpy( pkg, exe, n );
            pkg[n] = '\0';
            return( TRUE );
        }
    }
    return( FALSE );
}

/* Its own icon; for a package (ADR-0165), or a program inside one, the
 * icon its manifest names; else its program file's own (its first icon
 * resource, as a program object shows its program's icon); else its
 * class's. */
SOM_Scope HPOINTER SOMLINK wppg_wpQueryIcon( WPProgram *somSelf )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    HPOINTER       h = wrp_wps_own_icon( (WPObject *)somSelf );
    char           pkg[CCHMAXPATH];
    if( !h && _exe ) h = wrp_wps_package_icon( package_of( _exe, pkg ) ? pkg : _exe );
    if( !h && _exe && !package_of( _exe, pkg ) ) h = wrp_wps_program_icon( _exe );
    return( h ? h : WPProgram_parent_WPAbstract_wpQueryIcon( somSelf ) );
}

/* Start the program with `params` (NULL: its own), a running view. */
static HAPP start_program( WPProgram *somSelf, PSZ params )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    PROGDETAILS    pd;
    HAPP           happ;
    PUSEITEM       u;
    PVIEWITEM      v;
    if( !_exe ) return( NULLHANDLE );
    if( !_notify ) {
        WinRegisterClass( WinQueryAnchorBlock( HWND_DESKTOP ), PGM_NOTIFY_CLASS, notify_proc, 0, sizeof( ULONG ) );
        _notify = WinCreateWindow( HWND_OBJECT, PGM_NOTIFY_CLASS, "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
        if( !_notify ) return( NULLHANDLE );
        WinSetWindowPtr( _notify, 0, somSelf );
    }
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = _progc;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszTitle = _wpQueryTitle( somSelf );
    pd.pszExecutable = _exe;
    pd.pszParameters = params ? params : _params;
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
    return( happ );
}

SOM_Scope HWND SOMLINK wppg_wpOpen( WPProgram *somSelf, HWND hwndCnr, ULONG ulView, ULONG param )
{
    if( ulView == OPEN_DEFAULT ) ulView = _wpQueryDefaultView( somSelf );
    if( ulView != OPEN_RUNNING ) return( WPProgram_parent_WPAbstract_wpOpen( somSelf, hwndCnr, ulView, param ) );
    return( (HWND)start_program( somSelf, NULL ) );
}

/* ---- Files dropped on it ---- */

/* `params` with `file` in place of each "%*", else after them; `file`
 * quoted when it holds a space. FALSE when it does not fit in `out`. */
BOOL wrp_wps_drop_params( const char *params, const char *file, char *out, ULONG size )
{
    char        name[CCHMAXPATH + 2];
    const char *p = params ? params : "";
    ULONG       n = 0, len;
    BOOL        put = FALSE;
    if( strchr( file, ' ' ) ) {
        if( strlen( file ) + 3 > sizeof( name ) ) return( FALSE );
        name[0] = '"';
        strcpy( name + 1, file );
        strcat( name, "\"" );
    } else {
        if( strlen( file ) + 1 > sizeof( name ) ) return( FALSE );
        strcpy( name, file );
    }
    len = (ULONG)strlen( name );
    while( *p ) {
        if( p[0] == '%' && p[1] == '*' ) {
            if( n + len >= size ) return( FALSE );
            memcpy( out + n, name, len );
            n += len;
            p += 2;
            put = TRUE;
        } else {
            if( n + 1 >= size ) return( FALSE );
            out[n++] = *p++;
        }
    }
    if( !put ) {
        if( n + len + 2 >= size ) return( FALSE );
        if( n ) out[n++] = ' ';
        memcpy( out + n, name, len );
        n += len;
    }
    out[n] = '\0';
    return( TRUE );
}

/* Every item must be a file system object (a file or a directory). */
SOM_Scope MRESULT SOMLINK wppg_wpDragOver( WPProgram *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo )
{
    WPProgramData *somThis = WPProgramGetData( somSelf );
    USHORT         i, n;
    (void)hwndCnr;
    if( !pdrgInfo || !_exe ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    n = (USHORT)DrgQueryDragitemCount( pdrgInfo );
    if( n == 0 ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    for( i = 0; i < n; i++ ) {
        BOOL      awoken;
        WPObject *obj = wrp_wps_drag_object( pdrgInfo, DrgQueryDragitemPtr( pdrgInfo, i ), &awoken );
        BOOL      file = obj && _somIsA( obj, _WPFileSystem );
        if( obj && awoken ) _wpUnlockObject( obj );
        if( !file ) return( MRFROM2SHORT( DOR_NEVERDROP, 0 ) );
    }
    return( MRFROM2SHORT( DOR_DROP, DO_UNKNOWN ) );
}

HAPP wrp_wps_start_with_file( WPObject *prog, const char *file )
{
    WPProgramData *somThis;
    char           params[PGM_PARAMS_MAX];
    if( !prog || !_somIsA( prog, _WPProgram ) ) return( NULLHANDLE );
    somThis = WPProgramGetData( (WPProgram *)prog );
    if( !wrp_wps_drop_params( _params, file, params, sizeof( params ) ) ) return( NULLHANDLE );
    return( start_program( (WPProgram *)prog, params ) );
}

/* A dropped file: the program started with its name. */
SOM_Scope MRESULT SOMLINK wppg_wpDrop( WPProgram *somSelf, HWND hwndCnr, PDRAGINFO pdrgInfo, PDRAGITEM pdrgItem )
{
    BOOL           awoken;
    WPObject      *obj = wrp_wps_drag_object( pdrgInfo, pdrgItem, &awoken );
    char           file[CCHMAXPATH];
    HAPP           happ = NULLHANDLE;
    (void)hwndCnr;
    if( !obj ) return( (MRESULT)RC_DROP_ERROR );
    if( _somIsA( obj, _WPFileSystem ) && _wpQueryFilename( (WPFileSystem *)obj, file, TRUE ) )
        happ = wrp_wps_start_with_file( (WPObject *)somSelf, file );
    if( awoken ) _wpUnlockObject( obj );
    return( (MRESULT)( happ ? RC_DROP_ITEMCOMPLETE : RC_DROP_ERROR ) );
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
    /* Inserted first, so they show in the order Program, Session,
     * Association (round six). */
    ok = wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_ASSOC ) != 0 && ok;
    ok = wrp_wps_add_page( somSelf, hwndNotebook, WRP_PAGE_SESSION ) != 0 && ok;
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
