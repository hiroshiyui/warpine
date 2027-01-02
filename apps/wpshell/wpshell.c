/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpshell.c - WPSHELL.EXE, the Workplace Shell process (ADR-0162).
 *
 * It holds the session's Workplace objects: it serves the pipe
 * \PIPE\WARPINE\WPS, and every other program's WinCreateObject,
 * WinSetObjectData, WinDestroyObject, WinOpenObject, WinMoveObject,
 * WinCopyObject and WinCreateShadow come to it there.
 * Creating the pipe is the claim on the session: a second shell finds it
 * taken and ends. In this process the host carries those calls out itself
 * (the profile records of ADR-0130); the shell then makes, updates, frees,
 * opens, moves, copies or shadows the object with libwps, here linked as WPSCLS.DLL, so class DLLs
 * share its WPObject.
 *
 * The pipe's thread posts each request to the main thread's object window
 * and waits for its answer, so the objects and their views live on the
 * thread that reads the shell's messages.
 *
 * At its start it gives every installed application (C:\WARPINE\APPS) a
 * program object in the Productivity folder: a directory <NAME> with
 * <NAME>.EXE (ADR-0150), or a package NAME.WAP dropped there (ADR-0165).
 *
 *   WPSHELL          serve the session's objects until asked to stop
 *   WPSHELL /DESKTOP the same, showing the session's desktop (<WP_DESKTOP>)
 *                    as the screen's background (ADR-0190): how the
 *                    session's service, WPSHELL.SVC, starts it
 *   WPSHELL /COLORPALETTE, /WALLPAPERPALETTE (with the others)
 *                    the Color or Wallpaper Palette opened (palette.c,
 *                    ADR-0208), as the Task Bar's Warpine menu opens them
 *   WPSHELL /Q       ask the running shell to stop
 *   WPSHELL /RESTORE ALWAYS|ASK|NEVER
 *                    whether the next desktop starts the programs open at
 *                    the last Shut down again (ADR-0199, session.c)
 *
 * On the session's message bus (ADR-0166, step 4) it serves
 * org.warpine.Shell (open an object, or a file with the program for its
 * type) and org.warpine.Notifications (a notification on the desktop),
 * through the skeleton somidl -s bus writes for sdk/include/wrpsvc.idl.
 * A package calling the Shell opens no object, and only files in its own
 * data folder or its manifest's grants (ADR-0167 step 3, asked of the bus
 * by WrpBusQueryCallerAccess) that are no program or script, with the
 * program their name is associated with when that is in C:\WARPINE\APPS
 * (a package, or one of Warpine's applications); a notification shows the
 * package that sent it. Notifications go to the host's desktop first
 * (ADR-0171 step 3, WrpNotifyHost on a thread of their own, the
 * summary "<ID>: title" for a package), and to Warpine's desktop when the
 * host has no notification service or WARPINE_NOTIFICATIONS=desktop; at
 * most 5 in 10 s from one sender (a package by its ID, other programs
 * together), the rest dropped.
 *
 * Requests (Warpine's own format, as src/loader/pmwp_objects.rs writes
 * them): the operation, two numbers, then four strings, each a 16-bit
 * length and its bytes; the answer is one 32-bit number.
 */
#include <os2.h>
#include "../common/syscolors.h"
#include <ctype.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wpdesk.h>
#include <wpdisk.h>
#include <wpdrives.h>
#include <wprootf.h>
#include <wptrash.h>
#include <wplaunch.h>
#include <wpprint.h>
#include <wppgm.h>
#include <wpshadow.h>
#include <wptrans.h>
#include "wrpsvc.ih"
#include "wrpsvc_bus.h"
#include "session.h"
#include "palette.h"
#include "recovery.h"
#include "../common/pkgversion.h"
#include "../common/texts.h"

/* WPSCLS.DLL (wpdesk.c): an object's title as the views show it. */
extern PSZ wrp_wps_shown_title( WPObject *obj );

#define WPS_PIPE      "\\PIPE\\WARPINE\\WPS"
#define PIPE_BUFFER   32768
#define MAX_STRING    4096
#define OP_CREATE     1
#define OP_SET_DATA   2
#define OP_DESTROY    3
#define OP_OPEN       4
#define OP_QUIT       5
#define OP_MOVE       6
#define OP_COPY       7
#define OP_SHADOW     8
#define OP_SAVE       9
#define OPEN_CONCURRENT 0x80000000UL
#define WM_WPS_REQUEST  ( WM_USER + 1 )
#define WM_SHOW_NOTES   ( WM_USER + 2 )
#define SHELL_CLASS     "WrpWorkplaceShell"
#define NOTE_CLASS      "WrpNotification"
#define NOTE_TIMER      1
/* The hidden window's: the next try to go back on the bus. */
#define BUS_TIMER       2
#define NOTE_SHOWN_MS   8000
#define NOTE_MAX        8          /* notifications shown at once */
#define NOTE_CX         320
#define NOTE_CY         96
#define NOTE_TEXT       255        /* characters of a title or text shown */
#define NOTE_WAITING    16         /* notifications waiting for the host */
#define NOTE_ICON       32         /* pels a side of a package's icon on the host */
#define NOTE_ACTIONS    4          /* action pairs a NotifyEx call may give */
#define NOTE_ACTION     64         /* bytes of an action's key or label, with its NUL */
#define NOTE_WATCHED    16         /* NotifyEx notifications whose events are awaited */
#define REASON_EXPIRED   1         /* Closed's reasons (the specification's) */
#define REASON_DISMISSED 2
#define NOTE_BUTTON_ID  100        /* the first action button's ID */
#define NOTE_BUTTON_CX  96
#define NOTE_BUTTON_CY  24
#define NOTE_BUTTON_GAP 4
#define NOTE_ROW_CY     ( NOTE_BUTTON_CY + 2 * NOTE_BUTTON_GAP )   /* the buttons' row */
#define REASON_UNDEFINED 4
#define NOTE_OBJECT     "/org/warpine/Notifications"   /* the signals' object */
#define SENDER_LIMIT    5          /* notifications one sender shows ... */
#define SENDER_MS       10000      /* ... within this many milliseconds */
#define SENDERS         16         /* senders remembered */
#define SENDER_ID       128        /* the longest package ID kept */

/* A request taken apart: its strings NUL-terminated copies. */
typedef struct {
    ULONG op, a, b;
    char  s[4][MAX_STRING + 1];
} REQUEST;

static HWND  hwnd_shell;
static HPIPE pipe;
static HEV   done;
static ULONG answer_of;
/* The request the pipe's thread hands to the main thread, and whether one
 * waits: WM_WPS_REQUEST's own parameters are never read, so a message
 * another program posts to this window carries out nothing of its own
 * (code review 2026-12-06). */
static REQUEST        pending;
static volatile ULONG has_pending;
/* Round nine S1: the pipe is served from the start, refusing every
 * request while the Recovery Choices window waits (the profile it may put
 * back is not read yet), then holding them until the Shell is ready. */
static volatile ULONG recovering;
static HEV            ready;

/* The request in `msg` (`len` bytes) into `r`; FALSE when it is malformed. */
static BOOL parse( const unsigned char *msg, ULONG len, REQUEST *r )
{
    ULONG at = 12, i;
    if( len < 12 ) return( FALSE );
    memcpy( &r->op, msg, 4 );
    memcpy( &r->a, msg + 4, 4 );
    memcpy( &r->b, msg + 8, 4 );
    for( i = 0; i < 4; i++ ) {
        USHORT n;
        if( at + 2 > len ) return( FALSE );
        memcpy( &n, msg + at, 2 );
        at += 2;
        if( n > MAX_STRING || at + n > len ) return( FALSE );
        memcpy( r->s[i], msg + at, n );
        r->s[i][n] = '\0';
        at += n;
    }
    return( at == len );
}

/* The object of handle `h`, made or awakened (locked by wpclsQueryObject). */
static WPObject *object( HOBJECT h )
{
    return( h ? _wpclsQueryObject( _WPObject, h ) : 0 );
}

/* The folder of handle `h`, made or awakened and locked; 0 for none or an
 * object that is no folder. */
static WPFolder *folder( HOBJECT h )
{
    WPObject *obj = object( h );
    if( obj && !_somIsA( obj, _WPFolder ) ) { _wpUnlockObject( obj ); obj = 0; }
    return( (WPFolder *)obj );
}

/* Move, copy or shadow the object of handle `h` into the folder of handle
 * `dest` (WinMoveObject / WinCopyObject / WinCreateShadow): the handle of
 * the object moved (it may change: a file's handle follows its path), of
 * the copy or of the shadow; 0 when it cannot be done. */
static HOBJECT place( ULONG op, HOBJECT h, HOBJECT dest )
{
    WPObject *obj = object( h ), *made = 0;
    WPFolder *to = folder( dest );
    HOBJECT   answer = 0;
    if( obj && to ) {
        switch( op ) {
        case OP_MOVE:
            if( _wpMoveObject( obj, to ) ) answer = _wpQueryHandle( obj );
            break;
        case OP_COPY:
            made = _wpCopyObject( obj, to, FALSE );
            break;
        case OP_SHADOW:
            made = _wpCreateShadowObject( obj, to, FALSE );
            break;
        }
        if( made ) answer = _wpQueryHandle( made );
    }
    if( to ) _wpUnlockObject( to );
    if( obj ) _wpUnlockObject( obj );
    return( answer );
}

/* Carry out request `r` with libwps; its answer. */
static ULONG carry_out( REQUEST *r )
{
    WPObject *obj;
    ULONG     ok = 0;
    switch( r->op ) {
    case OP_CREATE: {
        /* The host here records it (ADR-0130); made now, here. */
        HOBJECT h = WinCreateObject( r->s[0], r->s[1], r->s[2], r->s[3], r->a );
        if( h && ( obj = object( h ) ) ) _wpUnlockObject( obj );
        return( h );
    }
    case OP_SET_DATA:
        /* Queued by the host, applied to the awake object at once. */
        if( ( ok = WinSetObjectData( r->a, r->s[0] ) ) && ( obj = object( r->a ) ) ) _wpUnlockObject( obj );
        return( ok );
    case OP_DESTROY:
        /* A class this process cannot load leaves only its record. */
        if( !( obj = object( r->a ) ) ) return( WinDestroyObject( r->a ) );
        _wpUnlockObject( obj );
        return( _wpFree( obj ) );
    case OP_OPEN:
        if( !( obj = object( r->a ) ) ) return( 0 );
        ok = ( r->b & OPEN_CONCURRENT ? _wpViewObject( obj, NULLHANDLE, r->b & ~OPEN_CONCURRENT, 0 )
                                      : _wpOpen( obj, NULLHANDLE, r->b & ~OPEN_CONCURRENT, 0 ) ) != NULLHANDLE;
        _wpUnlockObject( obj );
        return( ok );
    case OP_MOVE:
    case OP_COPY:
    case OP_SHADOW:
        return( place( r->op, r->a, r->b ) );
    case OP_SAVE:
        /* WinSaveObject: now, or (fAsync) with the next deferred saves. */
        if( !( obj = object( r->a ) ) ) return( 0 );
        ok = r->b ? _wpSaveDeferred( obj ) : _wpSaveImmediate( obj );
        _wpUnlockObject( obj );
        return( ok );
    }
    return( 0 );
}

/* One line per request: what it was, its answer and the object's title. */
static void report( const REQUEST *r, ULONG answer )
{
    static const char *const names[] = { "?", "create", "set", "destroy", "open", "?", "move", "copy", "shadow", "save" };
    HOBJECT   h = r->op == OP_CREATE || ( r->op >= OP_MOVE && r->op <= OP_SHADOW ) ? answer : r->a;
    WPObject *obj = r->op != OP_DESTROY && h ? object( h ) : 0;
    printf( "wpshell: %s%s%s -> %lu%s%s%s\n", names[r->op <= OP_SAVE ? r->op : 0],
            r->op == OP_CREATE ? " " : "", r->op == OP_CREATE ? r->s[0] : "", (unsigned long)answer, obj ? " '" : "", obj ? _wpQueryTitle( obj ) : "", obj ? "'" : "" );
    if( obj ) _wpUnlockObject( obj );
    fflush( stdout );
}

/* ---- The bus services (ADR-0166, step 4) ---- */

static HBUS                       bus;
static const WRPBUSMESSAGE       *bus_msg;   /* the call being carried out */
static org_warpine_Shell         *shell_service;
static org_warpine_Notifications *note_service;
static ULONG                      notes_shown;

/* The package the call came from, or NULL. */
static const char *caller_package( void )
{
    return( bus_msg && bus_msg->szPackage[0] ? bus_msg->szPackage : NULL );
}

/* Refuse the call with org::warpine::Shell::Denied. */
static void deny( Environment *ev, const char *why )
{
    org_warpine_Shell_Denied *d = SOMMalloc( sizeof( *d ) );
    if( d && ( d->why = SOMMalloc( strlen( why ) + 1 ) ) ) strcpy( d->why, why );
    somSetException( ev, USER_EXCEPTION, ex_org_warpine_Shell_Denied, d );
}

/* Open object h in its default view. */
static ULONG open_default( HOBJECT h )
{
    WPObject *obj = h ? object( h ) : 0;
    ULONG     ok;
    if( !obj ) return( 0 );
    ok = _wpViewObject( obj, NULLHANDLE, OPEN_DEFAULT, 0 ) != NULLHANDLE;
    _wpUnlockObject( obj );
    return( ok );
}

static int same_text( const char *a, const char *b, size_t n )
{
    for( ; n; n--, a++, b++ ) {
        int x = ( *a >= 'a' && *a <= 'z' ) ? *a - 32 : *a, y = ( *b >= 'a' && *b <= 'z' ) ? *b - 32 : *b;
        if( x != y ) return( 0 );
        if( !x ) return( 1 );
    }
    return( 1 );
}

/* Whether a file is a program or a script, which opening would run. */
static int runs( const char *path )
{
    static const char *const kinds[] = { "EXE", "COM", "CMD", "BAT", "WAP", "DLL", "REX", "ERX", "PIF", "SYS" };
    const char *dot = strrchr( path, '.' ), *slash = strrchr( path, '\\' );
    size_t      i;
    if( !dot || ( slash && dot < slash ) ) return( 0 );
    for( i = 0; i < sizeof( kinds ) / sizeof( kinds[0] ); i++ )
        if( strlen( dot + 1 ) == strlen( kinds[i] ) && same_text( dot + 1, kinds[i], 4 ) ) return( 1 );
    return( 0 );
}

SOM_Scope void SOMLINK wrpset_ColorsChanged( org_warpine_Settings *somSelf, Environment *ev )
{
    /* The desktop server serves org.warpine.Settings; nothing here. */
    (void)somSelf; (void)ev;
}

SOM_Scope void SOMLINK wrpset_CountryChanged( org_warpine_Settings *somSelf, Environment *ev )
{
    (void)somSelf; (void)ev;
}

SOM_Scope void SOMLINK wrpset_LocaleChanged( org_warpine_Settings *somSelf, Environment *ev )
{
    (void)somSelf; (void)ev;
}

/* ---- Object calls for packages (ADR-0170) ----
 *
 * Every object a package makes is its own: the Shell records its package
 * by the object's ID in the user profile (OWNERS_APP, kept from packages'
 * processes), and its IDs are <PKG_<package ID>_name>. */
#define OWNERS_APP     "WrpWPS:Owners"
#define APPS_DIR       "C:\\WARPINE\\APPS"
#define PKG_ID_PREFIX  "<PKG_"
#define PKG_OBJECTS    64          /* objects one package may keep */
#define ID_MAX         ( CCHMAXPATH + 16 )
#define SETUP_MAX      ( 4 * CCHMAXPATH )

/* Whether object ID id is owned by package pkg. */
static int owned_by( const char *id, const char *pkg )
{
    char owner[CCHMAXPATHCOMP + 1];
    return( PrfQueryProfileString( HINI_USERPROFILE, OWNERS_APP, (PSZ)id, "", owner, sizeof( owner ) ) && owner[0]
            && strcmp( owner, pkg ) == 0 );
}

/* Whether package pkg may change, open or destroy the object of ID id
 * (handle h, 0 when there is none): an ID of its own, and an object it
 * made. */
static int may_touch( const char *id, const char *pkg, HOBJECT h )
{
    size_t prefix = strlen( PKG_ID_PREFIX ), plen = strlen( pkg );
    if( strncmp( id, PKG_ID_PREFIX, prefix ) != 0 || strncmp( id + prefix, pkg, plen ) != 0 || id[prefix + plen] != '_' ) return( 0 );
    return( !h || owned_by( id, pkg ) );
}

/* The user profile's keys of application app in buf (cb bytes): their
 * length, 0 for none. The list ends in two NULs inside buf even when it
 * was cut short (a truncated list has no double NUL; ADR-0191). */
static ULONG key_list( const char *app, char *buf, ULONG cb )
{
    ULONG n = PrfQueryProfileString( HINI_USERPROFILE, (PSZ)app, NULL, "", buf, cb - 2 );
    buf[n] = buf[n + 1] = '\0';
    return( n );
}

/* How many objects package pkg owns. */
static ULONG owned_count( const char *pkg )
{
    static char keys[65536];
    char       *k;
    ULONG       n = 0;
    if( !key_list( OWNERS_APP, keys, sizeof( keys ) ) ) return( 0 );
    for( k = keys; *k; k += strlen( k ) + 1 ) n += owned_by( k, pkg );
    return( n );
}

/* The setup keys a package may give, and whether their value must be YES
 * (the NO... styles only take abilities away; NODELETE, NOMOVE and
 * NOTVISIBLE would take the object from the user). */
#define FOR_ANY      0
#define FOR_SHADOW   1
#define FOR_PROGRAM  2
static const struct { const char *key; int yes_only; int cls; } package_keys[] = {
    { "TITLE", 0, FOR_ANY }, { "OBJECTID", 0, FOR_ANY }, { "DEFAULTVIEW", 0, FOR_ANY }, { "HELPPANEL", 0, FOR_ANY },
    { "NOCOPY", 1, FOR_ANY }, { "NODRAG", 1, FOR_ANY }, { "NODROP", 1, FOR_ANY }, { "NOLINK", 1, FOR_ANY },
    { "NOSHADOW", 1, FOR_ANY }, { "NOPRINT", 1, FOR_ANY }, { "NORENAME", 1, FOR_ANY }, { "NOSETTINGS", 1, FOR_ANY },
    { "SHADOWID", 0, FOR_SHADOW },
    /* An icon file of its own, by its path in the package (round five);
     * an icon resource of a module of its own (round six). */
    { "ICONFILE", 0, FOR_ANY }, { "ICONRESOURCE", 0, FOR_ANY },
    /* A program object of the package's own program (ADR-0170 step 2):
     * never STARTUPDIR (its data folder, always), SET (its environment is
     * Warpine's) or PROGTYPE (from its program). */
    { "EXENAME", 0, FOR_PROGRAM }, { "PARAMETERS", 0, FOR_PROGRAM },
    { "MINIMIZED", 1, FOR_PROGRAM }, { "MAXIMIZED", 1, FOR_PROGRAM }, { "NOAUTOCLOSE", 1, FOR_PROGRAM },
};

/* Package pkg's file in C:\WARPINE\APPS (into `file`, CCHMAXPATH) and
 * its main program (into `program`, CCHMAXPATH), as package_objects finds
 * them (the newest of several); 0 when it is not installed there. */
static int package_file( const char *pkg, char *file, char *program )
{
    static WRPPACKAGE info = { .cb = sizeof( info ) };
    HDIR                  dir = HDIR_CREATE;
    FILEFINDBUF3          ff;
    ULONG                 found = 1;
    int                   ok = 0;
    char                  path[CCHMAXPATH], version[sizeof( info.szVersion )];
    if( DosFindFirst( APPS_DIR "\\*.WAP", &dir, FILE_NORMAL | FILE_READONLY | FILE_ARCHIVED, &ff, sizeof( ff ), &found, FIL_STANDARD ) )
        return( 0 );
    do {
        int len = snprintf( path, sizeof( path ), APPS_DIR "\\%s", ff.achName );
        if( len < 0 || (size_t)len >= sizeof( path ) || strpbrk( ff.achName, ";,>" ) ) continue;
        if( WrpQueryPackage( path, &info ) == NO_ERROR && strcmp( info.szId, pkg ) == 0
            && ( !ok || newer_version( info.szVersion, version ) ) ) {
            strcpy( file, path );
            strcpy( version, info.szVersion );
            snprintf( program, CCHMAXPATH, "%s", info.szProgram );
            ok = 1;
        }
    } while( found = 1, !DosFindNext( dir, &ff, sizeof( ff ), &found ) );
    DosFindClose( dir );
    return( ok );
}

/* Whether `name` may name a file of extension `ext` in a package from
 * inside it: a relative path (no drive, no leading or trailing separator,
 * no . or .. part, nothing a setup string separates on). */
static int name_in_package( const char *name, const char *ext );

/* ... a program: an .EXE. */
static int program_name_in_package( const char *name )
{
    return( name_in_package( name, "EXE" ) );
}

static int name_in_package( const char *name, const char *ext )
{
    const char *part = name, *dot;
    size_t      len = strlen( name );
    if( !len || strpbrk( name, ":;,<>*?\"|" ) || name[0] == '\\' || name[0] == '/' ) return( 0 );
    while( part ) {
        const char *end = strpbrk( part, "\\/" );
        size_t      n = end ? (size_t)( end - part ) : strlen( part );
        if( n == 0 || ( n == 1 && part[0] == '.' ) || ( n == 2 && part[0] == '.' && part[1] == '.' ) ) return( 0 );
        part = end ? end + 1 : NULL;
    }
    dot = strrchr( name, '.' );
    return( dot && !strpbrk( dot, "\\/" ) && strlen( dot + 1 ) == 3 && same_text( dot + 1, ext, 3 ) );
}

/* The package's own ID for an object ID it gave (in `id`, of `cb`): the
 * prefix added when missing; NULL when it is another package's or does not
 * fit an object ID. */
static const char *own_id( const char *pkg, const char *given, char *id, size_t cb )
{
    size_t len = strlen( given ), prefix = strlen( PKG_ID_PREFIX ), plen = strlen( pkg );
    int    n;
    /* One <...>, with no separator of a setup string in it. */
    if( len < 3 || given[0] != '<' || given[len - 1] != '>' || strpbrk( given + 1, "<;," )
        || strchr( given + 1, '>' ) != given + len - 1 ) return( NULL );
    if( strncmp( given, PKG_ID_PREFIX, prefix ) == 0 ) {
        /* Already prefixed: only by its own ID. */
        if( strncmp( given + prefix, pkg, plen ) != 0 || given[prefix + plen] != '_' ) return( NULL );
        n = snprintf( id, cb, "%s", given );
    } else {
        n = snprintf( id, cb, PKG_ID_PREFIX "%s_%.*s>", pkg, (int)( len - 2 ), given + 1 );
    }
    return( n < 0 || (size_t)n >= cb ? NULL : id );
}

/* The class of package keys object h takes (it exists or not). */
static int object_class( HOBJECT h )
{
    WPObject *obj = h ? object( h ) : 0;
    int       cls = obj && _somIsA( obj, _WPProgram ) ? FOR_PROGRAM : FOR_SHADOW;
    if( obj ) _wpUnlockObject( obj );
    return( cls );
}

/* Checks a package's setup string `setup` for an object of class `cls`
 * (FOR_SHADOW or FOR_PROGRAM; `creating`: NOT_CREATED when it is there,
 * CREATED, or UPDATED by being created again) and writes the one the Shell gives (`out`,
 * SETUP_MAX): only package_keys of that class, an OBJECTID made its own
 * (into `id`, ID_MAX; when `creating`, one is made when none is given), a
 * SHADOWID naming its own object or a file its grants or data folder hold,
 * an EXENAME naming the package's own program (written as its .WAP in
 * C:\WARPINE\APPS) or another of its programs (written as its path
 * through the .WAP). NULL when allowed, else why not. */
#define NOT_CREATED  0
#define CREATED      1
#define UPDATED      2
static const char *package_setup( const char *pkg, const char *setup, int cls, int creating, char *out, char *id )
{
    char   buf[SETUP_MAX], *item, *next;
    size_t used = 0, i;
    int    has_id = 0, has_link = 0, n;
    if( strlen( setup ) >= sizeof( buf ) ) return( "the setup string is too long" );
    strcpy( buf, setup );
    out[0] = '\0';
    for( item = buf; item && *item; item = next ) {
        char *eq, *value;
        int   known = -1;
        if( ( next = strchr( item, ';' ) ) != NULL ) *next++ = '\0';
        while( *item == ' ' ) item++;
        if( !*item ) continue;
        if( !( eq = strchr( item, '=' ) ) ) return( "a setup key without a value" );
        *eq = '\0';
        value = eq + 1;
        for( i = 0; i < sizeof( package_keys ) / sizeof( package_keys[0] ); i++ )
            if( strlen( item ) == strlen( package_keys[i].key ) && same_text( item, package_keys[i].key, strlen( item ) ) ) known = (int)i;
        if( known < 0 || ( package_keys[known].cls != FOR_ANY && package_keys[known].cls != cls ) )
            return( "a setup key a package may not give" );
        if( package_keys[known].yes_only && !same_text( value, "YES", 4 ) ) return( "a style a package may only set" );
        /* A shadow's title is its object's name: changing it renames the
         * object (wpSetTitle), which a package's grant may only let it
         * read. At creation it names the shadow alone; created again, it
         * keeps the title it has. */
        if( creating == UPDATED && cls == FOR_SHADOW && strcmp( package_keys[known].key, "TITLE" ) == 0 ) continue;
        if( !creating && cls == FOR_SHADOW && strcmp( package_keys[known].key, "TITLE" ) == 0 )
            return( "a shadow's title is its object's name" );
        if( strcmp( package_keys[known].key, "OBJECTID" ) == 0 ) {
            if( !creating ) return( "an object's ID stays" );
            if( !own_id( pkg, value, id, ID_MAX ) ) return( "an object ID not the package's own" );
            has_id = 1;
            continue;   /* written last, as the Shell made it */
        }
        if( strcmp( package_keys[known].key, "SHADOWID" ) == 0 ) {
            char  target[CCHMAXPATH];
            ULONG access = 0;
            if( !creating ) return( "a shadow's object stays" );
            if( value[0] == '<' ) {
                if( !own_id( pkg, value, target, sizeof( target ) ) || !owned_by( target, pkg ) )
                    return( "a shadow of an object not the package's own" );
            } else if( runs( value ) || DosQueryPathInfo( value, FIL_QUERYFULLNAME, target, sizeof( target ) )
                       || WrpBusQueryCallerAccess( bus, bus_msg->ulCall, target, &access ) != NO_ERROR
                       || !( access & WRPBUS_ACCESS_READ ) ) {
                return( "a shadow of a file the package's grants or data folder do not hold" );
            }
            n = snprintf( out + used, SETUP_MAX - used, "SHADOWID=%s;", target );
            has_link = 1;
        } else if( strcmp( package_keys[known].key, "EXENAME" ) == 0 ) {
            char file[CCHMAXPATH], program[CCHMAXPATH];
            if( !creating ) return( "a program object's program stays" );
            if( !package_file( pkg, file, program ) ) return( "the package is not installed in C:\\WARPINE\\APPS" );
            if( strlen( value ) == strlen( program ) && same_text( value, program, strlen( program ) ) ) {
                /* Its main program: the package itself. */
                n = snprintf( out + used, SETUP_MAX - used, "EXENAME=%s;", file );
            } else {
                /* Another of its programs, by its path in the package: named
                 * through its .WAP (ADR-0170 addendum), an OS/2 program
                 * there (its type read from inside the package). */
                char  inner[CCHMAXPATH], *c;
                ULONG type = 0;
                int   len = snprintf( inner, sizeof( inner ), "%s\\%s", file, value );
                if( len < 0 || len >= (int)sizeof( inner ) ) return( "the program's name is too long" );
                for( c = inner + strlen( file ); *c; c++ ) if( *c == '/' ) *c = '\\';
                if( !program_name_in_package( value ) || DosQueryAppType( inner, &type ) != NO_ERROR || type == 0 )
                    return( "a program object of a program not the package's own" );
                n = snprintf( out + used, SETUP_MAX - used, "EXENAME=%s;", inner );
            }
            has_link = 1;
        } else if( strcmp( package_keys[known].key, "ICONFILE" ) == 0 ) {
            /* An icon file in the package, by its path there: written as
             * its path through the .WAP, read through the package's file
             * by whoever shows the object (ADR-0170 addendum 2026-12-13). */
            char        file[CCHMAXPATH], program[CCHMAXPATH], inner[CCHMAXPATH], *c;
            FILESTATUS3 st;
            int         len;
            if( !name_in_package( value, "ICO" ) ) return( "an icon file not the package's own" );
            if( !package_file( pkg, file, program ) ) return( "the package is not installed in C:\\WARPINE\\APPS" );
            len = snprintf( inner, sizeof( inner ), "%s\\%s", file, value );
            if( len < 0 || len >= (int)sizeof( inner ) ) return( "the icon file's name is too long" );
            for( c = inner + strlen( file ); *c; c++ ) if( *c == '/' ) *c = '\\';
            if( DosQueryPathInfo( inner, FIL_STANDARD, &st, sizeof( st ) ) != NO_ERROR || ( st.attrFile & FILE_DIRECTORY ) )
                return( "an icon file the package does not hold" );
            n = snprintf( out + used, SETUP_MAX - used, "ICONFILE=%s;", inner );
        } else if( strcmp( package_keys[known].key, "ICONRESOURCE" ) == 0 ) {
            /* id,module: an icon resource of an .EXE or .DLL in the
             * package, by its path there; written as the module's path
             * through the .WAP, read from its file without loading it
             * (WrpLoadModuleIcon, round six). */
            char          file[CCHMAXPATH], program[CCHMAXPATH], inner[CCHMAXPATH], *c, *end;
            const char   *module = strchr( value, ',' );
            unsigned long id = strtoul( value, &end, 10 );
            FILESTATUS3   st;
            int           len;
            if( !module || end != module || id == 0 || id > 0xFFFFUL ) return( "an icon resource that is no id,module" );
            module++;
            if( !name_in_package( module, "DLL" ) && !name_in_package( module, "EXE" ) )
                return( "an icon resource of a module not the package's own" );
            if( !package_file( pkg, file, program ) ) return( "the package is not installed in C:\\WARPINE\\APPS" );
            len = snprintf( inner, sizeof( inner ), "%s\\%s", file, module );
            if( len < 0 || len >= (int)sizeof( inner ) ) return( "the module's name is too long" );
            for( c = inner + strlen( file ); *c; c++ ) if( *c == '/' ) *c = '\\';
            if( DosQueryPathInfo( inner, FIL_STANDARD, &st, sizeof( st ) ) != NO_ERROR || ( st.attrFile & FILE_DIRECTORY ) )
                return( "an icon resource of a module the package does not hold" );
            /* The value as wpSetup reads it, in CCHMAXPATH bytes (code
             * review 2026-12-14: a longer one was dropped in silence). */
            len = snprintf( file, sizeof( file ), "%lu,%s", id, inner );
            if( len < 0 || len >= (int)sizeof( file ) ) return( "the module's path is too long for an icon resource" );
            n = snprintf( out + used, SETUP_MAX - used, "ICONRESOURCE=%s;", file );
        } else if( strcmp( package_keys[known].key, "HELPPANEL" ) == 0 ) {
            char *end;
            unsigned long panel = strtoul( value, &end, 10 );
            if( !*value || *end || panel > 0xFFFFUL ) return( "a help panel that is no number" );
            n = snprintf( out + used, SETUP_MAX - used, "HELPPANEL=%lu;", panel );
        } else {
            n = snprintf( out + used, SETUP_MAX - used, "%s=%s;", package_keys[known].key, value );
        }
        if( n < 0 || (size_t)n >= SETUP_MAX - used ) return( "the setup string is too long" );
        used += (size_t)n;
    }
    if( creating && !has_link ) return( cls == FOR_PROGRAM ? "a program object needs EXENAME" : "a shadow needs SHADOWID" );
    if( creating && !has_id ) {
        /* One of its own, the first free. */
        ULONG k;
        for( k = 1; k <= PKG_OBJECTS * 2; k++ ) {
            snprintf( id, ID_MAX, PKG_ID_PREFIX "%s_OBJECT%lu>", pkg, (unsigned long)k );
            if( !WinQueryObject( id ) ) break;
        }
    }
    if( creating ) {
        n = snprintf( out + used, SETUP_MAX - used, "OBJECTID=%s", id );
        if( n < 0 || (size_t)n >= SETUP_MAX - used ) return( "the setup string is too long" );
    }
    return( NULL );
}

/* A copy of s for the bus's answer (the caller frees it). */
static string answer_string( const char *s )
{
    string r = SOMMalloc( strlen( s ) + 1 );
    if( r ) strcpy( r, s );
    return( r );
}

/* Refused to package pkg: logged, and Denied. */
static void refuse( Environment *ev, const char *what, const char *arg, const char *pkg, const char *why )
{
    printf( "wpshell: bus %s %s refused to %s: %s\n", what, arg, pkg, why );
    fflush( stdout );
    deny( ev, why );
}

SOM_Scope string SOMLINK wrpshl_CreateObject( org_warpine_Shell *somSelf, Environment *ev, string className, string title,
                                              string setup, string location, unsigned long flags )
{
    const char *pkg = caller_package(), *why = NULL;
    static char made_setup[SETUP_MAX];
    char        id[ID_MAX] = "";
    HOBJECT     h, there = NULLHANDLE;
    WPObject   *obj;
    int         cls = strcmp( className, "WPProgram" ) == 0 ? FOR_PROGRAM : FOR_SHADOW;
    (void)somSelf;
    if( !pkg ) {
        /* A program outside packages: as WinCreateObject; its OBJECTID. */
        const char *at = strstr( setup, "OBJECTID=" );
        h = WinCreateObject( className, title, setup, location, flags );
        if( h && ( obj = object( h ) ) ) _wpUnlockObject( obj );
        if( at ) snprintf( id, sizeof( id ), "%.*s", (int)strcspn( at + 9, ";" ), at + 9 );
        printf( "wpshell: bus create %s -> %lu\n", className, (unsigned long)h );
        fflush( stdout );
        return( answer_string( h ? id : "" ) );
    }
    if( strcmp( className, "WPShadow" ) != 0 && strcmp( className, "WPProgram" ) != 0 )
        why = "a package makes only shadows and program objects";
    else if( strcmp( location, "<WP_DESKTOP>" ) != 0 && strcmp( location, "<WP_TOOLS>" ) != 0 )
        why = "a package's objects go on the desktop or in Productivity";
    else if( flags > CO_UPDATEIFEXISTS ) why = "unknown flags";
    else why = package_setup( pkg, setup, cls, CREATED, made_setup, id );
    if( !why && ( there = WinQueryObject( id ) ) != NULLHANDLE && !owned_by( id, pkg ) ) why = "an object ID not the package's own";
    if( !why && !there && owned_count( pkg ) >= PKG_OBJECTS ) why = "the package keeps 64 objects already";
    if( !why && there && flags == CO_UPDATEIFEXISTS ) {
        /* The object that is there is set up: by its own class, whatever
         * this call names, and a shadow's title is its object's. */
        if( object_class( there ) != cls ) why = "the object is of another class";
        else why = package_setup( pkg, setup, cls, UPDATED, made_setup, id );
        if( cls == FOR_SHADOW ) title = "";
    }
    if( why ) {
        refuse( ev, "create", className, pkg, why );
        return( answer_string( "" ) );
    }
    h = WinCreateObject( className, title, made_setup, location, flags );
    if( h ) {
        PrfWriteProfileString( HINI_USERPROFILE, OWNERS_APP, id, (PSZ)pkg );
        if( ( obj = object( h ) ) ) _wpUnlockObject( obj );
    }
    printf( "wpshell: bus create %s %s for %s -> %lu [%s]\n", className, id, pkg, (unsigned long)h, made_setup );
    fflush( stdout );
    return( answer_string( h ? id : "" ) );
}

SOM_Scope boolean SOMLINK wrpshl_SetObjectData( org_warpine_Shell *somSelf, Environment *ev, string id, string setup )
{
    const char *pkg = caller_package(), *why = NULL;
    static char made_setup[SETUP_MAX];
    char        unused[ID_MAX];
    HOBJECT     h = WinQueryObject( id );
    WPObject   *obj;
    BOOL        ok;
    (void)somSelf;
    if( pkg ) {
        if( !may_touch( id, pkg, h ) ) why = "an object not the package's own";
        else why = package_setup( pkg, setup, object_class( h ), NOT_CREATED, made_setup, unused );
        if( why ) {
            refuse( ev, "set", id, pkg, why );
            return( FALSE );
        }
        setup = made_setup;
    }
    ok = h && WinSetObjectData( h, setup );
    if( ok && ( obj = object( h ) ) ) _wpUnlockObject( obj );
    printf( "wpshell: bus set %s -> %lu\n", id, (unsigned long)ok );
    fflush( stdout );
    return( ok );
}

SOM_Scope boolean SOMLINK wrpshl_DestroyObject( org_warpine_Shell *somSelf, Environment *ev, string id )
{
    const char *pkg = caller_package();
    HOBJECT     h = WinQueryObject( id );
    WPObject   *obj;
    BOOL        ok = FALSE;
    (void)somSelf;
    if( pkg && !may_touch( id, pkg, h ) ) {
        refuse( ev, "destroy", id, pkg, "an object not the package's own" );
        return( FALSE );
    }
    if( h ) {
        if( ( obj = object( h ) ) != 0 ) {
            _wpUnlockObject( obj );
            ok = _wpFree( obj );
        } else {
            ok = WinDestroyObject( h );
        }
    }
    if( ok ) PrfWriteProfileString( HINI_USERPROFILE, OWNERS_APP, id, NULL );
    printf( "wpshell: bus destroy %s -> %lu\n", id, (unsigned long)ok );
    fflush( stdout );
    return( ok );
}


/* WPSCLS.DLL's helpers for this process (sdk/wps/wpsint.h; Warpine's own). */
extern HAPP      wrp_wps_start_with_file( WPObject *prog, const char *file );
extern WPObject *wrp_wps_program_by_name( const char *name );
extern ULONG     wrp_wps_programs_by_name( const char *name, WPObject **out );

/* Whether program object prog may open a package's file: a program in
 * C:\WARPINE\APPS, a package there (it runs under its own manifest) or one
 * of Warpine's applications (ADR-0167, decision 6). */
static int program_for_packages( WPObject *prog )
{
    static const char apps[] = "C:\\WARPINE\\APPS\\";
    ULONG             cb = 0;
    PPROGDETAILS      d;
    int               ok;
    if( !prog || !_somIsA( prog, _WPProgram ) || !_wpQueryProgDetails( (WPProgram *)prog, NULL, &cb ) || !cb
        || !( d = malloc( cb ) ) ) return( 0 );
    ok = _wpQueryProgDetails( (WPProgram *)prog, d, &cb ) && d->pszExecutable
         && same_text( d->pszExecutable, apps, sizeof( apps ) - 1 ) && !strstr( d->pszExecutable, ".." );
    free( d );
    return( ok );
}

/* A package's file (ADR-0167 step 3): one its data folder or grants hold,
 * by their real names (WrpBusQueryCallerAccess), no program or script,
 * opened by the program its name is associated with (its .TYPE, which the
 * package could have set, ignored) when that program may open it: 1 when
 * it started, 0 when not, -1 refused (the exception set). */
static const char *package_may_open( const char *full )
{
    ULONG access = 0;
    if( !full[0] ) return( "no such file" );
    if( runs( full ) ) return( "a package opens no program or script" );
    if( WrpBusQueryCallerAccess( bus, bus_msg->ulCall, full, &access ) != NO_ERROR || !( access & WRPBUS_ACCESS_READ ) )
        return( "a package opens only files its grants or data folder hold" );
    return( NULL );
}

/* The program objects that may open file `full` for package pkg (NULL: a
 * program outside packages), into `out` (WPMENUID_OPENAS_MAX): those its
 * name is associated with, in order, for a package only those in
 * C:\WARPINE\APPS (ADR-0167 addendum: the first of them is OpenFile's,
 * not the first associated one, which a package may not use). */
static ULONG openers( const char *pkg, const char *full, WPObject **out )
{
    WPObject *all[WPMENUID_OPENAS_MAX];
    ULONG     n = wrp_wps_programs_by_name( full, all ), i, kept = 0;
    for( i = 0; i < n; i++ ) if( !pkg || program_for_packages( all[i] ) ) out[kept++] = all[i];
    return( kept );
}

/* The opener of `full` whose object ID is `id` (NULL: the first). */
static WPObject *opener( const char *pkg, const char *full, const char *id )
{
    WPObject *found[WPMENUID_OPENAS_MAX];
    ULONG     n = openers( pkg, full, found ), i;
    for( i = 0; i < n; i++ ) {
        PSZ own = _wpQueryObjectID( found[i] );
        if( !id || ( own && strcmp( own, id ) == 0 ) ) return( found[i] );
    }
    return( NULL );
}

static int refuse_file( Environment *ev, const char *pkg, const char *full, const char *why )
{
    printf( "wpshell: bus open file %s refused to %s: %s\n", full[0] ? full : "?", pkg ? pkg : "a program", why );
    fflush( stdout );
    deny( ev, why );
    return( -1 );
}

static int open_for_package( Environment *ev, const char *pkg, const char *full )
{
    WPObject   *prog;
    const char *why = package_may_open( full );
    if( !why && !( prog = opener( pkg, full, NULL ) ) ) why = "no program a package may use opens this file";
    if( why ) return( refuse_file( ev, pkg, full, why ) );
    return( wrp_wps_start_with_file( prog, full ) != NULLHANDLE );
}

/* Whether object h is a shadow of a file or directory: its fully
 * qualified name into `file` (CCHMAXPATH). */
static int shadowed_file( HOBJECT h, char *file )
{
    WPObject *obj = h ? object( h ) : 0, *of;
    int       found = 0;
    if( obj && _somIsA( obj, _WPShadow ) && ( of = _wpQueryShadowedObject( (WPShadow *)obj, FALSE ) ) != 0
        && _somIsA( of, _WPFileSystem ) ) {
        found = _wpQueryFilename( (WPFileSystem *)of, file, TRUE ) != NULL;
    }
    if( obj ) _wpUnlockObject( obj );
    return( found );
}

SOM_Scope boolean SOMLINK wrpshl_OpenObject( org_warpine_Shell *somSelf, Environment *ev, string id )
{
    const char *pkg = caller_package();
    HOBJECT     h = WinQueryObject( id );
    ULONG       ok;
    char        file[CCHMAXPATH];
    (void)somSelf;
    if( pkg && !may_touch( id, pkg, h ) ) {
        printf( "wpshell: bus open object %s refused to %s\n", id, pkg );
        fflush( stdout );
        deny( ev, "a package opens only Workplace objects it made" );
        return( FALSE );
    }
    if( pkg && shadowed_file( h, file ) ) {
        /* Its shadow of a file opens as OpenFile would (ADR-0170 addendum):
         * with a program in C:\WARPINE\APPS, the grant asked again. */
        int r = open_for_package( ev, pkg, file );
        if( r < 0 ) return( FALSE );
        ok = (ULONG)r;
    } else {
        ok = open_default( h );
    }
    printf( "wpshell: bus open object %s -> %lu\n", id, (unsigned long)ok );
    fflush( stdout );
    return( ok != 0 );
}

SOM_Scope boolean SOMLINK wrpshl_OpenFile( org_warpine_Shell *somSelf, Environment *ev, string path )
{
    char        full[CCHMAXPATH];
    const char *pkg = caller_package();
    ULONG       ok = 0;
    (void)somSelf;
    if( DosQueryPathInfo( path, FIL_QUERYFULLNAME, full, sizeof( full ) ) ) full[0] = '\0';
    if( pkg ) {
        int r = open_for_package( ev, pkg, full );
        if( r < 0 ) return( FALSE );
        ok = (ULONG)r;
    } else if( full[0] ) ok = open_default( WinQueryObject( full ) );
    printf( "wpshell: bus open file %s -> %lu\n", full[0] ? full : path, (unsigned long)ok );
    fflush( stdout );
    return( ok != 0 );
}

SOM_Scope _IDL_SEQUENCE_string SOMLINK wrpshl_QueryOpeners( org_warpine_Shell *somSelf, Environment *ev, string path )
{
    _IDL_SEQUENCE_string ids;
    WPObject            *found[WPMENUID_OPENAS_MAX];
    char                 full[CCHMAXPATH];
    const char          *pkg = caller_package(), *why;
    ULONG                n, i;
    (void)somSelf;
    ids._maximum = ids._length = 0;
    ids._buffer = NULL;
    if( DosQueryPathInfo( path, FIL_QUERYFULLNAME, full, sizeof( full ) ) ) full[0] = '\0';
    if( pkg && ( why = package_may_open( full ) ) != NULL ) { refuse_file( ev, pkg, full, why ); return( ids ); }
    n = full[0] ? openers( pkg, full, found ) : 0;
    if( n && ( ids._buffer = (string *)SOMMalloc( n * sizeof( string ) ) ) != NULL ) {
        for( i = 0; i < n; i++ ) {
            PSZ id = _wpQueryObjectID( found[i] );
            /* Only objects with an ID can be named back (APPS's have one). */
            if( id && *id && ( ids._buffer[ids._length] = (string)SOMMalloc( strlen( id ) + 1 ) ) != NULL )
                strcpy( ids._buffer[ids._length++], id );
        }
        ids._maximum = n;
    }
    printf( "wpshell: bus openers of %s for %s -> %lu\n", full[0] ? full : path, pkg ? pkg : "a program", ids._length );
    fflush( stdout );
    return( ids );
}

SOM_Scope boolean SOMLINK wrpshl_OpenFileWith( org_warpine_Shell *somSelf, Environment *ev, string path, string program )
{
    char        full[CCHMAXPATH];
    const char *pkg = caller_package(), *why = NULL;
    WPObject   *prog = NULL;
    ULONG       ok;
    (void)somSelf;
    if( DosQueryPathInfo( path, FIL_QUERYFULLNAME, full, sizeof( full ) ) ) full[0] = '\0';
    if( pkg ) why = package_may_open( full );
    else if( !full[0] ) why = "no such file";
    if( !why && !( prog = opener( pkg, full, program ) ) ) why = "not a program that may open this file";
    if( why ) { refuse_file( ev, pkg, full, why ); return( FALSE ); }
    ok = wrp_wps_start_with_file( prog, full ) != NULLHANDLE;
    printf( "wpshell: bus open file %s with %s -> %lu\n", full, program, (unsigned long)ok );
    fflush( stdout );
    return( ok != 0 );
}

/* ChooseOpener (ADR-0167 addendum 2026-12-16): the user's own choice of
 * the program that opens a caller's file, in a window of the Shell (a
 * package cannot answer it for the user). The file and its openers are
 * checked while the call is served, as QueryOpeners' are, and kept; the
 * choice starts the program then, its object found again by its ID and,
 * for a package, still one in C:\WARPINE\APPS. At most CHOOSERS at once. */
#define CHOOSERS        4
#define CHOOSER_CLASS   "WrpOpenerChooser"
#define CHOOSER_ID      128         /* the longest object ID kept */
#define CHOOSER_LIST    10
#define CHOOSER_TEXT    11
#define CHOOSER_CX      320
#define CHOOSER_CY      200

typedef struct {
    char  full[CCHMAXPATH];
    char  pkg[SENDER_ID];          /* "" for a program outside packages */
    ULONG n;
    char  ids[WPMENUID_OPENAS_MAX][CHOOSER_ID];
} CHOOSER;

static ULONG choosers;

/* Start the chooser's selected program with its file. */
static void chooser_open( HWND hwnd, CHOOSER *c )
{
    SHORT     i = SHORT1FROMMR( WinSendDlgItemMsg( hwnd, CHOOSER_LIST, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    WPObject *prog;
    ULONG     ok = 0;
    if( i < 0 || (ULONG)i >= c->n ) return;
    prog = object( WinQueryObject( c->ids[i] ) );
    if( prog && ( !c->pkg[0] || program_for_packages( prog ) ) ) ok = wrp_wps_start_with_file( prog, c->full ) != NULLHANDLE;
    if( prog ) _wpUnlockObject( prog );
    printf( "wpshell: chooser opened %s with %s for %s -> %lu\n", c->full, c->ids[i], c->pkg[0] ? c->pkg : "a program", (unsigned long)ok );
    fflush( stdout );
    WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
}

static MRESULT EXPENTRY chooser_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    CHOOSER *c = WinQueryWindowPtr( hwnd, QWL_USER );
    switch( msg ) {
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_DIALOGBACKGROUND );
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_CONTROL:
        if( c && SHORT1FROMMP( mp1 ) == CHOOSER_LIST && SHORT2FROMMP( mp1 ) == LN_ENTER ) chooser_open( hwnd, c );
        return( 0 );
    case WM_COMMAND:
        if( c && SHORT1FROMMP( mp1 ) == DID_OK ) { chooser_open( hwnd, c ); return( 0 ); }
        if( SHORT1FROMMP( mp1 ) == DID_CANCEL ) {
            printf( "wpshell: chooser for %s cancelled\n", c ? c->full : "?" );
            fflush( stdout );
            WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        }
        return( 0 );
    case WM_CLOSE:
        WinPostMsg( hwnd, WM_COMMAND, MPFROMSHORT( DID_CANCEL ), 0 );
        return( 0 );
    case WM_DESTROY:
        free( c );
        if( choosers ) choosers--;
        break;
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The chooser's window for c (taken over), active, its list focused. */
static int show_chooser( CHOOSER *c, WPObject **found )
{
    ULONG       style = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER, i;
    HWND        frame, client, list, label;
    LONG        face = SYSCLR_DIALOGBACKGROUND;
    char        caption[CCHMAXPATH + SENDER_ID + 64], text[CCHMAXPATH + 64];
    const char *name = strrchr( c->full, '\\' );
    LONG        cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), cy = WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN );
    /* The caller named, so one package cannot pass for another. */
    snprintf( caption, sizeof( caption ), c->pkg[0] ? T( OPEN_WITH_FOR ) : T( OPEN_WITH ), c->pkg );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &style, CHOOSER_CLASS, caption, 0, NULLHANDLE, 0, &client );
    if( !frame ) return( 0 );
    WinSetWindowPtr( client, QWL_USER, c );
    choosers++;
    snprintf( text, sizeof( text ), T( OPEN_WHAT_WITH ), name ? name + 1 : c->full );
    label = WinCreateWindow( client, WC_STATIC, text, SS_TEXT | DT_LEFT | DT_VCENTER | WS_VISIBLE, 8, CHOOSER_CY - 60,
                             CHOOSER_CX - 24, 20, client, HWND_TOP, CHOOSER_TEXT, NULL, NULL );
    /* On the window's face, as a dialog's text is. */
    if( label ) WinSetPresParam( label, PP_BACKGROUNDCOLORINDEX, sizeof( face ), &face );
    list = WinCreateWindow( client, WC_LISTBOX, "", LS_NOADJUSTPOS | WS_VISIBLE | WS_TABSTOP, 8, 44, CHOOSER_CX - 24,
                            CHOOSER_CY - 110, client, HWND_TOP, CHOOSER_LIST, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, T( OPEN_BUTTON ), BS_PUSHBUTTON | BS_DEFAULT | WS_VISIBLE | WS_TABSTOP, 8, 8, 80, 26, client,
                     HWND_TOP, DID_OK, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, T( CANCEL ), BS_PUSHBUTTON | WS_VISIBLE | WS_TABSTOP, 96, 8, 80, 26, client, HWND_TOP,
                     DID_CANCEL, NULL, NULL );
    for( i = 0; i < c->n; i++ ) {
        PSZ title = wrp_wps_shown_title( found[i] );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( title && *title ? title : c->ids[i] ) );
    }
    WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
    WinSetWindowPos( frame, HWND_TOP, ( cx - CHOOSER_CX ) / 2, ( cy - CHOOSER_CY ) / 2, CHOOSER_CX, CHOOSER_CY,
                     SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ZORDER | SWP_ACTIVATE );
    WinSetFocus( HWND_DESKTOP, list );
    return( 1 );
}

SOM_Scope boolean SOMLINK wrpshl_ChooseOpener( org_warpine_Shell *somSelf, Environment *ev, string path )
{
    WPObject   *found[WPMENUID_OPENAS_MAX];
    char        full[CCHMAXPATH];
    const char *pkg = caller_package(), *why = NULL;
    CHOOSER    *c;
    ULONG       n = 0, i;
    (void)somSelf;
    if( DosQueryPathInfo( path, FIL_QUERYFULLNAME, full, sizeof( full ) ) ) full[0] = '\0';
    if( pkg ) why = package_may_open( full );
    else if( !full[0] ) why = "no such file";
    if( why ) { refuse_file( ev, pkg, full, why ); return( FALSE ); }
    if( choosers >= CHOOSERS ) { refuse_file( ev, pkg, full, "too many choices asked at once" ); return( FALSE ); }
    if( !( c = calloc( 1, sizeof( *c ) ) ) ) return( FALSE );
    snprintf( c->full, sizeof( c->full ), "%s", full );
    snprintf( c->pkg, sizeof( c->pkg ), "%s", pkg ? pkg : "" );
    n = openers( pkg, full, found );
    /* Only objects with an ID can be found again (APPS's have one). */
    for( i = 0; i < n; i++ ) {
        PSZ id = _wpQueryObjectID( found[i] );
        if( id && *id && strlen( id ) < CHOOSER_ID ) {
            found[c->n] = found[i];
            snprintf( c->ids[c->n++], CHOOSER_ID, "%s", id );
        }
    }
    printf( "wpshell: bus chooser for %s for %s: %lu programs", full, pkg ? pkg : "a program", (unsigned long)c->n );
    for( i = 0; i < c->n; i++ ) printf( "%s%s", i ? " " : ": ", c->ids[i] );
    printf( "\n" );
    fflush( stdout );
    if( c->n == 0 || !show_chooser( c, found ) ) { free( c ); return( FALSE ); }
    return( TRUE );
}

/* RecordSession (ADR-0199 addendum): a package's program recorded for the
 * next session while Shut down marks the user profile, as its .WAP in
 * C:\WARPINE\APPS (its main program) or a path through it (another of its
 * programs), so it is restored as that package and with no more rights.
 * Only a package may ask: the others record themselves. */
/* Whether program object h is among group's (SGH_ROOT: the desktop's)
 * as the Shell's own PrfQueryProgramTitles lists them: by the location
 * the user profile records, whether or not the folder's directory exists
 * yet. */
static int in_group( HOBJECT h, HPROGRAM group )
{
    ULONG      n = 0, need = group ? PrfQueryProgramTitles( HINI_USERPROFILE, group, NULL, 0, &n ) : 0, i;
    PROGTITLE *t;
    int        found = 0;
    if( !need || !( t = (PROGTITLE *)malloc( need ) ) ) return( 0 );
    if( PrfQueryProgramTitles( HINI_USERPROFILE, group, t, need, &n ) == need )
        for( i = 0; i < n && !found; i++ ) found = t[i].hprog == h;
    free( t );
    return( found );
}

/* QueryProgram (ADR-0170 addendum 2026-12-18): a program object's
 * details for a package's PrfQueryDefinition and PrfQueryProgramTitles,
 * which read the Shell's objects through it: its title, program,
 * parameters, start-up folder, PROG_* type and folder ID, read with the
 * Shell's own PrfQueryDefinition. A package asks only of its own. */
#define PROGRAM_FIELDS 6
SOM_Scope _IDL_SEQUENCE_string SOMLINK wrpshl_QueryProgram( org_warpine_Shell *somSelf, Environment *ev, string id )
{
    _IDL_SEQUENCE_string fields;
    const char          *pkg = caller_package();
    HOBJECT              h = WinQueryObject( id );
    PROGDETAILS         *d = NULL;
    char                 progc[12];
    const char          *strings[PROGRAM_FIELDS], *where = "";
    ULONG                need, i;
    (void)somSelf;
    fields._maximum = fields._length = 0;
    fields._buffer = NULL;
    if( pkg && !may_touch( id, pkg, h ) ) {
        refuse( ev, "query program", id, pkg, "an object not the package's own" );
        return( fields );
    }
    if( h && object_class( h ) == FOR_PROGRAM && ( need = PrfQueryDefinition( HINI_USERPROFILE, h, NULL, 0 ) ) != 0
        && ( d = (PROGDETAILS *)malloc( need ) ) != NULL && PrfQueryDefinition( HINI_USERPROFILE, h, d, need ) == need ) {
        if( in_group( h, SGH_ROOT ) ) where = "<WP_DESKTOP>";
        else if( in_group( h, WinQueryObject( "<WP_TOOLS>" ) ) ) where = "<WP_TOOLS>";
        snprintf( progc, sizeof( progc ), "%lu", (unsigned long)d->progt.progc );
        strings[0] = d->pszTitle ? d->pszTitle : "";
        strings[1] = d->pszExecutable ? d->pszExecutable : "";
        strings[2] = d->pszParameters ? d->pszParameters : "";
        strings[3] = d->pszStartupDir ? d->pszStartupDir : "";
        strings[4] = progc;
        strings[5] = where;
        if( ( fields._buffer = (string *)SOMMalloc( PROGRAM_FIELDS * sizeof( string ) ) ) != NULL ) {
            fields._maximum = PROGRAM_FIELDS;
            for( i = 0; i < PROGRAM_FIELDS; i++ ) {
                if( !( fields._buffer[i] = answer_string( strings[i] ) ) ) break;
                fields._length++;
            }
        }
    }
    free( d );
    printf( "wpshell: bus query program %s for %s -> %lu%s%s\n", id, pkg ? pkg : "a program", (unsigned long)fields._length,
            where[0] ? " in " : "", where );
    fflush( stdout );
    return( fields );
}

SOM_Scope boolean SOMLINK wrpshl_RecordSession( org_warpine_Shell *somSelf, Environment *ev, string program, string parameters,
                                                string pos )
{
    char        file[CCHMAXPATH], main_program[CCHMAXPATH], target[CCHMAXPATH], *c;
    const char *pkg = caller_package();
    ULONG       type = 0;
    int         ok, len;
    (void)somSelf;
    if( !pkg ) { deny( ev, "a program outside packages records itself" ); return( FALSE ); }
    if( !package_file( pkg, file, main_program ) ) { deny( ev, "the package is not installed in C:\\WARPINE\\APPS" ); return( FALSE ); }
    for( c = main_program; *c; c++ ) if( *c == '/' ) *c = '\\';
    if( strlen( program ) == strlen( main_program ) && same_text( program, main_program, strlen( program ) ) ) {
        snprintf( target, sizeof( target ), "%s", file );
    } else {
        len = snprintf( target, sizeof( target ), "%s\\%s", file, program );
        if( len < 0 || len >= (int)sizeof( target ) ) { deny( ev, "the program's name is too long" ); return( FALSE ); }
        for( c = target + strlen( file ); *c; c++ ) if( *c == '/' ) *c = '\\';
        if( !program_name_in_package( program ) || DosQueryAppType( target, &type ) != NO_ERROR || type == 0 ) {
            deny( ev, "a program not the package's own" );
            return( FALSE );
        }
    }
    ok = session_record( target, parameters, pos );
    printf( "wpshell: bus record session %s for %s -> %d\n", target, pkg, ok );
    fflush( stdout );
    return( ok != 0 );
}

/* ---- The file portal (ADR-0211 decision 3) ---- */

static BOOL choosing;      /* a file dialog for a package is open */
static BOOL choose_keep;   /* its check box, read as it is accepted */

static MRESULT EXPENTRY choose_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_COMMAND && SHORT1FROMMP( mp1 ) == DID_OK )
        choose_keep = WinQueryButtonCheckstate( hwnd, WRP_DID_KEEP_CB ) != 0;
    return( WinDefFileDlgProc( hwnd, msg, mp1, mp2 ) );
}

SOM_Scope string SOMLINK wrpshl_ChooseFile( org_warpine_Shell *somSelf, Environment *ev, string title, string name,
                                            unsigned long flags )
{
    FILEDLG     fd;
    char        pkg[sizeof( ( (WRPBUSMESSAGE *)0 )->szPackage )], caption[200];
    const char *from = caller_package();
    BOOL        save = ( flags & 1 ) != 0, picked;
    APIRET      rc;
    (void)somSelf;
    if( !from ) { deny( ev, "a program outside packages shows its own dialog" ); return( answer_string( "" ) ); }
    if( choosing ) { deny( ev, "a file dialog for a package is open already" ); return( answer_string( "" ) ); }
    /* The call's record is another's while the dialog dispatches. */
    snprintf( pkg, sizeof( pkg ), "%s", from );
    memset( &fd, 0, sizeof( fd ) );
    fd.cbSize = sizeof( fd );
    fd.fl = FDS_CENTER | WRP_FDS_KEEPBOX | ( save ? FDS_SAVEAS_DIALOG : FDS_OPEN_DIALOG );
    /* The package first: its own title cannot push its name out of the
     * title bar (code review of ADR-0211's group A). */
    snprintf( caption, sizeof( caption ), "%s: %.60s", pkg, title && *title ? title : save ? T( SAVE_AS ) : T( OPEN ) );
    fd.pszTitle = caption;
    fd.pfnDlgProc = choose_proc;
    if( name ) snprintf( fd.szFullFile, sizeof( fd.szFullFile ), "%s", name );
    choosing = TRUE;
    choose_keep = FALSE;
    printf( "wpshell: bus choose file for %s: %s\n", pkg, caption );
    fflush( stdout );
    picked = WinFileDlg( HWND_DESKTOP, HWND_DESKTOP, &fd ) && fd.lReturn == DID_OK;
    choosing = FALSE;
    if( !picked ) {
        printf( "wpshell: bus choose file for %s: none picked\n", pkg );
        fflush( stdout );
        return( answer_string( "" ) );
    }
    rc = WrpGrantFile( pkg, fd.szFullFile, WRP_GRANT_WRITE | ( choose_keep ? WRP_GRANT_KEEP : 0 ) );
    printf( "wpshell: bus choose file for %s: %s%s -> %lu\n", pkg, fd.szFullFile, choose_keep ? " (kept)" : "", (unsigned long)rc );
    fflush( stdout );
    if( rc != NO_ERROR ) { deny( ev, "the file cannot be granted to a package" ); return( answer_string( "" ) ); }
    return( answer_string( fd.szFullFile ) );
}

/* ---- Dangerous grants (ADR-0211 decision 5) ---- */

static BOOL confirming;   /* the question is on the screen */

/* The most buttons of a question about a package. */
#define ASK_BUTTONS 3

typedef struct {
    int   text;   /* T_... */
    ULONG id;
} ASKBUTTON;

/* A question about a package, in a system-modal box: the answer's id, or
 * `last`, that of the last button, which is the default and changes nothing,
 * when the box was closed or could not be shown. No other button has a
 * mnemonic: the box takes the keys the moment it shows, and a letter typed
 * for another window must not answer it. */
static ULONG ask_about_package( const char *text, const char *title, const ASKBUTTON *buttons, ULONG count )
{
    static union { MB2INFO info; char room[sizeof( MB2INFO ) + ( ASK_BUTTONS - 1 ) * sizeof( MB2D )]; } box;
    ULONG answer, i, last = buttons[count - 1].id;
    memset( &box, 0, sizeof( box ) );
    box.info.cb = sizeof( MB2INFO ) + ( count - 1 ) * sizeof( MB2D );
    box.info.cButtons = count;
    box.info.flStyle = MB_WARNING | MB_SYSTEMMODAL | MB_MOVEABLE;
    for( i = 0; i < count; i++ ) {
        snprintf( (char *)box.info.mb2d[i].achText, sizeof( box.info.mb2d[i].achText ), "%s", app_text( buttons[i].text ) );
        box.info.mb2d[i].idButton = buttons[i].id;
        box.info.mb2d[i].flStyle = BS_PUSHBUTTON | ( i == count - 1 ? BS_DEFAULT : 0 );
    }
    confirming = TRUE;
    answer = WinMessageBox2( HWND_DESKTOP, HWND_DESKTOP, (PCSZ)text, (PCSZ)title, 0, &box.info );
    confirming = FALSE;
    for( i = 0; i < count; i++ ) if( answer == buttons[i].id ) return( answer );
    return( last );
}

/* `format` put at `at` of `text` (cb bytes), as much of it as fits; where
 * the next goes. */
static ULONG add( char *text, size_t cb, ULONG at, const char *format, ... )
{
    va_list args;
    int     n;
    va_start( args, format );
    n = vsnprintf( text + at, cb - at, format, args );
    va_end( args );
    return( n < 0 ? at : (size_t)n < cb - at ? at + (ULONG)n : (ULONG)cb - 1 );
}

/* The same for a line of its own with one value ("" for NULL). */
static ULONG add_line( char *text, size_t cb, ULONG at, const char *format, const char *value )
{
    return( add( text, cb, add( text, cb, at, format, value ? value : "" ), "\n" ) );
}

/* The longest list of grants the question shows. */
#define CONFIRM_GRANTS_TEXT 2048
#define GRANTS_ID           690

SOM_Scope boolean SOMLINK wrpshl_ConfirmGrants( org_warpine_Shell *somSelf, Environment *ev, string package, string name,
                                                string grants )
{
    static const ASKBUTTON buttons[] = { { T_ALLOW, GRANTS_ID + 1 }, { T_DO_NOT_ALLOW, GRANTS_ID } };
    static char text[CONFIRM_GRANTS_TEXT + 1024];
    ULONG       answer, n;
    (void)somSelf;
    if( caller_package() ) { deny( ev, "a package does not ask about grants" ); return( FALSE ); }
    if( confirming ) { deny( ev, "a question about grants is open already" ); return( FALSE ); }
    /* Never a list cut short: the answer allows all of it (code review of
     * ADR-0211's group A). Every drive and the network fit. */
    if( grants && strlen( grants ) > CONFIRM_GRANTS_TEXT ) { deny( ev, "too many grants to show" ); return( FALSE ); }
    n = add( text, sizeof( text ), 0, T( GRANTS_ASKED ), name ? name : "", package ? package : "" );
    add( text, sizeof( text ), n, "\n\n%s\n\n%s", grants ? grants : "", T( GRANTS_KEPT ) );
    printf( "wpshell: bus confirm grants of %s\n", package ? package : "" );
    fflush( stdout );
    answer = ask_about_package( text, T( GRANTS_TITLE ), buttons, 2 );
    printf( "wpshell: bus confirm grants of %s -> %s\n", package ? package : "", answer == GRANTS_ID + 1 ? "yes" : "no" );
    fflush( stdout );
    return( answer == GRANTS_ID + 1 );
}

/* The answers of ConfirmSigner, the box's buttons' ids after SIGNER_ID. */
#define SIGNER_ID       700
#define SIGNER_NOT      0
#define SIGNER_ONCE     1
#define SIGNER_TRUST    2

/* The signer's question (ADR-0226 item 5). What the package and the key
 * claim, Warpine's caller has cut to less than a line each; each has a line
 * of its own, so it cannot pass for a part of the question. */
SOM_Scope unsigned long SOMLINK wrpshl_ConfirmSigner( org_warpine_Shell *somSelf, Environment *ev, string package, string name,
                                                      string key, string signer, string warnings )
{
    static const ASKBUTTON buttons[] = {
        { T_TRUST, SIGNER_ID + SIGNER_TRUST }, { T_RUN_ONCE, SIGNER_ID + SIGNER_ONCE }, { T_DO_NOT_RUN, SIGNER_ID + SIGNER_NOT }
    };
    static char text[4096];
    ULONG       answer, n;
    (void)somSelf;
    if( caller_package() ) { deny( ev, "a package does not ask about signers" ); return( SIGNER_NOT ); }
    if( confirming ) { deny( ev, "a question about a package is open already" ); return( SIGNER_NOT ); }
    n = add( text, sizeof( text ), 0, "%s\n\n", T( SIGNER_NEW ) );
    n = add_line( text, sizeof( text ), n, T( PACKAGE ), package );
    n = add_line( text, sizeof( text ), n, T( CALLS_ITSELF ), name );
    n = add_line( text, sizeof( text ), n, T( KEY ), key );
    n = add_line( text, sizeof( text ), n, T( KEY_CLAIMS ), signer && *signer ? signer : T( NO_NAME ) );
    n = add( text, sizeof( text ), n, "%.400s%s\n", warnings ? warnings : "", warnings && *warnings ? "\n" : "" );
    add( text, sizeof( text ), n, "%s %s", T( SIGNER_COMPARE ), T( SIGNER_ASK ) );
    printf( "wpshell: bus confirm signer of %s\n", package ? package : "" );
    fflush( stdout );
    answer = ask_about_package( text, T( SIGNER_TITLE ), buttons, 3 ) - SIGNER_ID;
    printf( "wpshell: bus confirm signer of %s -> %s\n", package ? package : "",
            answer == SIGNER_TRUST ? "trust" : answer == SIGNER_ONCE ? "once" : "no" );
    fflush( stdout );
    return( answer );
}

#define UPDATE_ID 710

/* A newer version of an installed package (ADR-0232). */
SOM_Scope unsigned long SOMLINK wrpshl_ConfirmUpdate( org_warpine_Shell *somSelf, Environment *ev, string package, string name,
                                                      string installed, string version, string signer )
{
    static const ASKBUTTON buttons[] = { { T_REPLACE, UPDATE_ID + 1 }, { T_DO_NOT_RUN, UPDATE_ID } };
    static char text[2048];
    ULONG       answer, n;
    (void)somSelf;
    if( caller_package() ) { deny( ev, "a package does not ask about updates" ); return( 0 ); }
    if( confirming ) { deny( ev, "a question about a package is open already" ); return( 0 ); }
    n = add( text, sizeof( text ), 0, "%s\n\n", T( UPDATE_NEW ) );
    n = add_line( text, sizeof( text ), n, T( PACKAGE ), package );
    n = add_line( text, sizeof( text ), n, T( CALLS_ITSELF ), name );
    n = add_line( text, sizeof( text ), n, T( INSTALLED ), installed );
    n = add( text, sizeof( text ), n, T( THIS_ONE ), version ? version : "", signer ? signer : "" );
    add( text, sizeof( text ), n, "\n\n%s", T( UPDATE_ASK ) );
    printf( "wpshell: bus confirm update of %s\n", package ? package : "" );
    fflush( stdout );
    answer = ask_about_package( text, T( UPDATE_TITLE ), buttons, 2 ) - UPDATE_ID;
    printf( "wpshell: bus confirm update of %s -> %s\n", package ? package : "", answer ? "replace" : "no" );
    fflush( stdout );
    return( answer );
}

/* What a notification's window shows: its text, its NotifyEx id (0 for
 * Notify's), whose caller hears when it ends, and that call's action
 * labels, a button each (round eight S6). */
typedef struct {
    ULONG id;
    char  text[NOTE_TEXT + 1];
    ULONG labels;
    char  label[NOTE_ACTIONS][NOTE_ACTION];
} NOTEWIN;

/* A notification's window: its text and its action buttons, until its
 * timer ends it (expired) or a button is pressed (that action, then
 * dismissed, as a host's server tells it; ADR-0171 addendum). */
static MRESULT EXPENTRY note_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    NOTEWIN *win = WinQueryWindowPtr( hwnd, QWL_USER );
    char    *text = win ? win->text : NULL;
    switch( msg ) {
    case WM_PAINT: {
        RECTL rcl;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinQueryWindowRect( hwnd, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        rcl.xLeft += 6; rcl.xRight -= 6; rcl.yTop -= 4;
        if( win && win->labels ) rcl.yBottom += NOTE_ROW_CY;
        if( text ) WinDrawText( hps, -1, text, &rcl, SYSCLR_WINDOWTEXT, SYSCLR_WINDOW, DT_LEFT | DT_TOP | DT_WORDBREAK );
        WinEndPaint( hps );
        return( 0 );
    }
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) == NOTE_TIMER ) {
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, NOTE_TIMER );
            /* Its time ran out: a NotifyEx caller hears that it expired. */
            if( win && win->id ) WinPostMsg( hwnd_shell, WM_WRPHOSTNOTE, MPFROMLONG( win->id ),
                                             MPFROM2SHORT( WRPNOTE_CLOSED, REASON_EXPIRED ) );
            WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
            return( 0 );
        }
        break;
    case WM_COMMAND: {
        USHORT n = SHORT1FROMMP( mp1 );
        if( win && n >= NOTE_BUTTON_ID && n < NOTE_BUTTON_ID + win->labels ) {
            WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, NOTE_TIMER );
            if( win->id ) {
                WinPostMsg( hwnd_shell, WM_WRPHOSTNOTE, MPFROMLONG( win->id ),
                            MPFROM2SHORT( WRPNOTE_ACTION, n - NOTE_BUTTON_ID + 1 ) );
                WinPostMsg( hwnd_shell, WM_WRPHOSTNOTE, MPFROMLONG( win->id ),
                            MPFROM2SHORT( WRPNOTE_CLOSED, REASON_DISMISSED ) );
            }
            WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        }
        return( 0 );
    }
    case WM_CLOSE:
        /* Its title bar's close box: dismissed (WinDefWindowProc would
         * post WM_QUIT, ending the Shell). */
        WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, NOTE_TIMER );
        if( win && win->id ) WinPostMsg( hwnd_shell, WM_WRPHOSTNOTE, MPFROMLONG( win->id ),
                                         MPFROM2SHORT( WRPNOTE_CLOSED, REASON_DISMISSED ) );
        WinDestroyWindow( WinQueryWindow( hwnd, QW_PARENT ) );
        return( 0 );
    case WM_DESTROY:
        free( win );
        if( notes_shown ) notes_shown--;
        break;
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* A notification: its summary on the host, its caption on Warpine's
 * desktop (both naming a package that sent it, so it cannot pass for
 * another's), its text. */
typedef struct {
    char summary[NOTE_TEXT * 2 + 8];
    char caption[NOTE_TEXT * 2 + 8];
    char text[NOTE_TEXT + 1];
    /* The sending package's file in C:\WARPINE\APPS, whose icon goes
     * with it to the host (ADR-0171 addendum); empty for none. */
    char wap[CCHMAXPATH];
    /* NotifyEx's: its id (0 for Notify's), and its actions as
     * WrpNotifyHost takes them, key and label strings ended
     * by an empty one. */
    ULONG id;
    char  actions[NOTE_ACTIONS * 2 * NOTE_ACTION + 1];
} NOTE;

/* The NotifyEx notifications whose events are awaited: each id's caller
 * (its unique name on the bus) and action keys, under note_lock; the
 * oldest forgotten for a new one, a closed one at once. */
static struct {
    ULONG id;
    char  caller[WRPBUS_NAME_SIZE];
    char  keys[NOTE_ACTIONS][NOTE_ACTION];
    ULONG at;   /* when it was shown, to forget the oldest */
} watched[NOTE_WATCHED];
static ULONG watch_clock;

/* Notifications for Warpine's desktop, shown when WM_SHOW_NOTES comes (the
 * caller never waits for the window; the message carries nothing, so one
 * another program posts shows only what is queued); and those waiting for
 * the host's thread. Both under note_lock. */
static NOTE  note_queue[NOTE_MAX];
static ULONG notes_queued;
static NOTE  host_queue[NOTE_WAITING];
static ULONG host_queued;
static HMTX  note_lock;
static HEV   note_wake;

/* The index of id's watched entry, or -1; under note_lock. */
static int watched_slot( ULONG id )
{
    int i;
    for( i = 0; i < NOTE_WATCHED; i++ ) if( id && watched[i].id == id ) return( i );
    return( -1 );
}

/* A NotifyEx notification shown nowhere after all: its caller hears it
 * ended (round nine S1; Notify's, id 0, have nobody to tell). */
static void note_dropped( ULONG id )
{
    if( id ) WinPostMsg( hwnd_shell, WM_WRPHOSTNOTE, MPFROMLONG( id ), MPFROM2SHORT( WRPNOTE_CLOSED, REASON_UNDEFINED ) );
}

static void show_notes( void )
{
    ULONG i, n, style = FCF_TITLEBAR | FCF_BORDER;
    LONG  cx = WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN );
    static NOTE shown[NOTE_MAX];
    DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
    n = notes_queued;
    memcpy( shown, note_queue, n * sizeof( NOTE ) );
    notes_queued = 0;
    DosReleaseMutexSem( note_lock );
    for( i = 0; i < n; i++ ) {
        HWND  frame, client;
        char *body;
        if( notes_shown >= NOTE_MAX || !( body = malloc( sizeof( NOTEWIN ) ) ) ) {
            for( ; i < n; i++ ) note_dropped( shown[i].id );
            break;
        }
        NOTEWIN    *w = ( NOTEWIN * )body;
        const char *a = shown[i].actions;
        ULONG       k;
        memset( w, 0, sizeof( *w ) );
        w->id = shown[i].id;
        snprintf( w->text, NOTE_TEXT + 1, "%s", shown[i].text );
        /* Its actions' key and label pairs, ended by an empty key. */
        while( *a && w->labels < NOTE_ACTIONS ) {
            a += strlen( a ) + 1;
            snprintf( w->label[w->labels++], NOTE_ACTION, "%s", a );
            a += strlen( a ) + 1;
        }
        frame = WinCreateStdWindow( HWND_DESKTOP, 0, &style, NOTE_CLASS, shown[i].caption, 0, NULLHANDLE, 0, &client );
        if( !frame ) {
            free( body );
            for( ; i < n; i++ ) note_dropped( shown[i].id );
            break;
        }
        WinSetWindowPtr( client, QWL_USER, body );
        for( k = 0; k < w->labels; k++ ) {
            WinCreateWindow( client, WC_BUTTON, w->label[k], WS_VISIBLE | BS_PUSHBUTTON | BS_NOPOINTERFOCUS,
                             NOTE_BUTTON_GAP + ( LONG )k * ( NOTE_BUTTON_CX + NOTE_BUTTON_GAP ), NOTE_BUTTON_GAP,
                             NOTE_BUTTON_CX, NOTE_BUTTON_CY, client, HWND_TOP, NOTE_BUTTON_ID + k, NULL, NULL );
        }
        notes_shown++;
        /* Each a row of buttons taller than Notify's, so that stacked
         * ones never overlap. */
        WinSetWindowPos( frame, HWND_TOP, cx - NOTE_CX - 8, 8 + ( LONG )( notes_shown - 1 ) * ( NOTE_CY + NOTE_ROW_CY + 4 ),
                         NOTE_CX, NOTE_CY + ( w->labels ? NOTE_ROW_CY : 0 ), SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ZORDER );
        WinStartTimer( WinQueryAnchorBlock( client ), client, NOTE_TIMER, NOTE_SHOWN_MS );
    }
}

/* The host's thread: each waiting notification to the host's desktop,
 * and to Warpine's when the host has none for it (ERROR_NOT_SUPPORTED);
 * WrpNotifyHost may wait for the host, which the Shell's own
 * thread never does. */
static void APIENTRY host_notes( ULONG_PTR unused )
{
    NOTE   note;
    ULONG  posts;
    APIRET rc;
    (void)unused;
    for( ;; ) {
        DosWaitEventSem( note_wake, SEM_INDEFINITE_WAIT );
        DosResetEventSem( note_wake, &posts );
        for( ;; ) {
            DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
            if( host_queued == 0 ) { DosReleaseMutexSem( note_lock ); break; }
            note = host_queue[0];
            memmove( host_queue, host_queue + 1, --host_queued * sizeof( NOTE ) );
            DosReleaseMutexSem( note_lock );
            WRPHOSTNOTE shown = { sizeof( shown ), 0, note.summary, note.text, NULL, NULLHANDLE, NULLHANDLE, 0 };
            /* With its package's icon; without, if it has none. */
            if( note.wap[0] ) shown.hptrIcon = WrpLoadPackageIcon( note.wap, NOTE_ICON );
            if( note.id ) {
                /* NotifyEx's (ADR-0171 addendum): its events come to the
                 * Shell's window as WM_WRPHOSTNOTE, its id as ulUser. */
                if( note.actions[0] ) shown.pszActions = note.actions;
                shown.hwndNotify = hwnd_shell;
                shown.ulUser = note.id;
            }
            rc = WrpNotifyHost( &shown );
            if( shown.hptrIcon ) WinDestroyPointer( shown.hptrIcon );
            /* Shown nowhere: its caller hears it ended. */
            if( note.id && rc != NO_ERROR && rc != ERROR_NOT_SUPPORTED ) note_dropped( note.id );
            if( rc == ERROR_NOT_SUPPORTED ) {
                DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
                if( notes_queued < NOTE_MAX ) {
                    note_queue[notes_queued] = note;
                    if( notes_queued++ == 0 ) WinPostMsg( hwnd_shell, WM_SHOW_NOTES, 0, 0 );
                    note.id = 0;
                }
                DosReleaseMutexSem( note_lock );
                /* Past the windows' queue: dropped. */
                note_dropped( note.id );
            }
            printf( "wpshell: notification '%s'%s %s (%lu)\n", note.summary, note.wap[0] ? " with its icon" : "",
                    rc == NO_ERROR ? "on the host" : rc == ERROR_NOT_SUPPORTED ? "on Warpine's desktop" : "not shown", (unsigned long)rc );
            fflush( stdout );
        }
    }
}

/* Each sender's last SENDER_LIMIT notifications' times: a package by its
 * ID, every other program together under "". */
static struct { char id[SENDER_ID]; ULONG at[SENDER_LIMIT]; ULONG n; } senders[SENDERS];

/* Whether sender id may show one more now (ADR-0171: 5 in 10 s), counted
 * when it may. */
static int sender_admits( const char *id )
{
    ULONG now = 0, i, slot = SENDERS, oldest = 0;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof( now ) );
    for( i = 0; i < SENDERS && slot == SENDERS; i++ ) {
        if( senders[i].n && strncmp( senders[i].id, id, SENDER_ID ) == 0 ) slot = i;
    }
    if( slot == SENDERS ) {
        /* A new sender takes a free entry, or the one quiet longest. */
        for( i = 0; i < SENDERS; i++ ) {
            ULONG last = senders[i].n ? senders[i].at[( senders[i].n - 1 ) % SENDER_LIMIT] : 0;
            if( !senders[i].n ) { slot = i; break; }
            if( slot == SENDERS || now - last > oldest ) { slot = i; oldest = now - last; }
        }
        memset( &senders[slot], 0, sizeof( senders[0] ) );
        snprintf( senders[slot].id, SENDER_ID, "%s", id );
    }
    /* at[n % LIMIT] is the oldest of the last LIMIT. */
    if( senders[slot].n >= SENDER_LIMIT && now - senders[slot].at[senders[slot].n % SENDER_LIMIT] < SENDER_MS ) return( 0 );
    senders[slot].at[senders[slot].n++ % SENDER_LIMIT] = now;
    if( senders[slot].n >= 2 * SENDER_LIMIT ) senders[slot].n -= SENDER_LIMIT;
    return( 1 );
}

/* Queue a notification for the host's thread: Notify's (id 0), or
 * NotifyEx's with its actions and id, watched for its caller. FALSE when
 * it was dropped. */
static int queue_note( const char *title, const char *text, const char *actions, ULONG id,
                       char keys[NOTE_ACTIONS][NOTE_ACTION] )
{
    const char *pkg = caller_package();
    NOTE       *note;
    char        wap[CCHMAXPATH], program[CCHMAXPATH];
    if( !sender_admits( pkg ? pkg : "" ) ) {
        printf( "wpshell: bus notify from %s dropped: over %d in %d s\n", pkg ? pkg : "a program", SENDER_LIMIT, SENDER_MS / 1000 );
        fflush( stdout );
        return( 0 );
    }
    /* A package installed in C:\WARPINE\APPS: its icon goes along. */
    if( !pkg || !package_file( pkg, wap, program ) ) wap[0] = '\0';
    DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
    if( host_queued >= NOTE_WAITING ) { DosReleaseMutexSem( note_lock ); return( 0 ); }
    if( id ) {
        /* Watched before it is shown: its first event may come at once. */
        int i, slot = 0;
        for( i = 1; i < NOTE_WATCHED; i++ ) if( watched[i].at < watched[slot].at ) slot = i;
        watched[slot].id = id;
        watched[slot].at = ++watch_clock;
        snprintf( watched[slot].caller, sizeof( watched[slot].caller ), "%s", bus_msg ? bus_msg->szSender : "" );
        memcpy( watched[slot].keys, keys, sizeof( watched[slot].keys ) );
    }
    note = &host_queue[host_queued++];
    note->id = id;
    memcpy( note->actions, actions, sizeof( note->actions ) );
    snprintf( note->wap, sizeof( note->wap ), "%s", wap );
    snprintf( note->summary, sizeof( note->summary ), pkg ? "%s: %.255s" : "%.255s%s", pkg ? pkg : title, pkg ? title : "" );
    snprintf( note->caption, sizeof( note->caption ), pkg ? "%.255s (%s)" : "%.255s", title, pkg ? pkg : "" );
    snprintf( note->text, sizeof( note->text ), "%s", text );
    printf( "wpshell: bus notify '%s': %.255s\n", note->caption, text );
    fflush( stdout );
    DosReleaseMutexSem( note_lock );
    DosPostEventSem( note_wake );
    return( 1 );
}

SOM_Scope void SOMLINK wrpnot_Notify( org_warpine_Notifications *somSelf, Environment *ev, string title, string text )
{
    static const char none[NOTE_ACTIONS * 2 * NOTE_ACTION + 1];
    char              keys[NOTE_ACTIONS][NOTE_ACTION];
    (void)somSelf; (void)ev;
    memset( keys, 0, sizeof( keys ) );
    queue_note( title, text, none, 0, keys );
}

/* Whether s is an action's key: letters, digits, '-' and '_'. */
static int action_key( const char *s )
{
    if( !*s ) return( 0 );
    for( ; *s; s++ ) if( !isalnum( ( unsigned char )*s ) && *s != '-' && *s != '_' ) return( 0 );
    return( 1 );
}

/* NotifyEx (ADR-0171 addendum): Notify with actions, answered with the
 * notification's id; its events go to the caller alone (WM_WRPHOSTNOTE,
 * below). 0 for a list not of key and label pairs within the bounds, or
 * a notification dropped. */
SOM_Scope unsigned long SOMLINK wrpnot_NotifyEx( org_warpine_Notifications *somSelf, Environment *ev, string title, string text,
                                                 _IDL_SEQUENCE_string actions )
{
    static ULONG next_id;
    char         list[NOTE_ACTIONS * 2 * NOTE_ACTION + 1], keys[NOTE_ACTIONS][NOTE_ACTION];
    ULONG        i, at = 0, id;
    (void)somSelf; (void)ev;
    memset( list, 0, sizeof( list ) );
    memset( keys, 0, sizeof( keys ) );
    if( actions._length % 2 || actions._length > 2 * NOTE_ACTIONS ) {
        printf( "wpshell: bus notifyex refused: not key and label pairs\n" );
        fflush( stdout );
        return( 0 );
    }
    for( i = 0; i < actions._length; i++ ) {
        const char *a = actions._buffer[i];
        size_t      n = a ? strlen( a ) : NOTE_ACTION;
        if( n >= NOTE_ACTION || n == 0 || ( i % 2 == 0 && !action_key( a ) ) ) {
            printf( "wpshell: bus notifyex refused: action %lu\n", (unsigned long)i );
            fflush( stdout );
            return( 0 );
        }
        if( i % 2 == 0 ) memcpy( keys[i / 2], a, n + 1 );
        memcpy( list + at, a, n + 1 );
        at += n + 1;
    }
    DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
    if( ++next_id == 0 ) next_id = 1;
    id = next_id;
    DosReleaseMutexSem( note_lock );
    if( !queue_note( title, text, list, id, keys ) ) return( 0 );
    printf( "wpshell: bus notifyex %lu with %lu actions for %s\n", (unsigned long)id, (unsigned long)( actions._length / 2 ), bus_msg ? bus_msg->szSender : "?" );
    fflush( stdout );
    return( id );
}

/* The Shell's own signals, which it never hears. */
SOM_Scope void SOMLINK wrpnot_ActionInvoked( org_warpine_Notifications *somSelf, Environment *ev, unsigned long id, string key )
{
    (void)somSelf; (void)ev; (void)id; (void)key;
}

SOM_Scope void SOMLINK wrpnot_Closed( org_warpine_Notifications *somSelf, Environment *ev, unsigned long id, unsigned long reason )
{
    (void)somSelf; (void)ev; (void)id; (void)reason;
}

/* A NotifyEx notification's event (WM_WRPHOSTNOTE: mp1 its id), told to
 * its caller alone: a directed signal (WrpBusEmitTo). */
static void note_event( ULONG id, USHORT kind, USHORT value )
{
    char   caller[WRPBUS_NAME_SIZE], key[NOTE_ACTION];
    int    slot;
    APIRET rc = NO_ERROR;
    DosRequestMutexSem( note_lock, SEM_INDEFINITE_WAIT );
    slot = watched_slot( id );
    if( slot < 0 || ( kind == WRPNOTE_ACTION && ( value < 1 || value > NOTE_ACTIONS || !watched[slot].keys[value - 1][0] ) ) ) {
        DosReleaseMutexSem( note_lock );
        return;
    }
    snprintf( caller, sizeof( caller ), "%s", watched[slot].caller );
    if( kind == WRPNOTE_ACTION ) snprintf( key, sizeof( key ), "%s", watched[slot].keys[value - 1] );
    if( kind == WRPNOTE_CLOSED ) watched[slot].id = watched[slot].at = 0;   /* the first slot taken again */
    DosReleaseMutexSem( note_lock );
    if( !caller[0] ) return;
    if( kind == WRPNOTE_ACTION ) {
        rc = org_warpine_Notifications_BusEmitTo_ActionInvoked( bus, caller, NOTE_OBJECT, id, key );
        printf( "wpshell: notification %lu action %s to %s (%lu)\n", (unsigned long)id, key, caller, (unsigned long)rc );
    } else if( kind == WRPNOTE_CLOSED ) {
        rc = org_warpine_Notifications_BusEmitTo_Closed( bus, caller, NOTE_OBJECT, id, value );
        printf( "wpshell: notification %lu closed (%u) to %s (%lu)\n", (unsigned long)id, value, caller, (unsigned long)rc );
    }
    fflush( stdout );
}

/* When the shell went on the bus, and how long it waits (ms) before it goes
 * back on one that does not last (ADR-0223). */
#define BUS_SHORT_LINK 10000
#define BUS_FIRST_WAIT 1000
#define BUS_MAX_WAIT   60000
static ULONG bus_joined;
static ULONG bus_wait;

static ULONG ms_count( void )
{
    ULONG ms;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof( ms ) );
    return( ms );
}

/* On the bus and owning the shell's names there; NULL, or why not. */
static const char *take_names( void )
{
    if( WrpBusOpen( &bus ) ) return( "no bus" );
    if( WrpBusRequestName( bus, "org.warpine.Shell" ) || WrpBusRequestName( bus, "org.warpine.Notifications" ) )
        return( "its names taken" );
    WrpBusSetWindow( bus, hwnd_shell );
    bus_joined = ms_count();
    return( NULL );
}

/* The next try later: after a second, then twice as long each time. */
static void rejoin_later( void )
{
    bus_wait = bus_wait == 0 ? BUS_FIRST_WAIT : bus_wait * 2 > BUS_MAX_WAIT ? BUS_MAX_WAIT : bus_wait * 2;
    WinStartTimer( WinQueryAnchorBlock( hwnd_shell ), hwnd_shell, BUS_TIMER, bus_wait );
}

static void rejoin( void )
{
    const char *why = take_names();
    printf( "wpshell: back on the bus: %s\n", why ? why : "yes" );
    fflush( stdout );
    /* What came before the window was named is served with it. */
    if( why ) rejoin_later(); else WinPostMsg( hwnd_shell, WM_WRPBUS, 0, 0 );
}

/* The bus is gone (its broker died): back on a new one, at once unless two
 * in a row did not last. */
static void bus_lost( void )
{
    static ULONG lost;     /* bus_joined of the link found lost */
    static BOOL  was_short;
    BOOL         again;
    if( lost == bus_joined ) return;
    lost = bus_joined;
    again = was_short;
    was_short = ms_count() - bus_joined < BUS_SHORT_LINK;
    if( was_short && again ) { rejoin_later(); return; }
    if( !was_short ) bus_wait = 0;
    rejoin();
}

/* Every call and signal waiting on the bus, carried out. */
static void serve_bus( void )
{
    APIRET    rc;
    WRPBUSMESSAGE m = { .cb = sizeof( m ) };
    any       args;
    /* A call may be carried out inside another's (ChooseFile's dialog
     * dispatches messages): the outer one is the call again after it. */
    const WRPBUSMESSAGE *outer = bus_msg;
    while( ( rc = WrpBusGetMessage( bus, &m, &args, 0 ) ) == NO_ERROR ) {
        bus_msg = &m;
        if( !org_warpine_Shell_BusDispatch( bus, &m, &args, shell_service )
            && !org_warpine_Notifications_BusDispatch( bus, &m, &args, note_service ) ) {
            if( m.ulKind == WRPBUS_CALL ) WrpBusReplyError( bus, m.ulCall, "org.warpine.Error.UnknownInterface", m.szInterface );
            WrpBusFreeAny( &args );
        }
        bus_msg = outer;
    }
    if( rc == ERROR_BROKEN_PIPE ) bus_lost();
}

/* On the bus as org.warpine.Shell and org.warpine.Notifications. */
static const char *join_bus( void )
{
    const char *why;
    shell_service = org_warpine_ShellNew();
    note_service = org_warpine_NotificationsNew();
    if( !shell_service || !note_service ) return( "no services" );
    why = take_names();
    if( why ) { rejoin_later(); return( why ); }
    serve_bus();
    return( "on the bus" );
}

static MRESULT EXPENTRY shell_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_SHOW_NOTES ) {
        show_notes();
        return( 0 );
    }
    if( msg == WM_WRPBUS ) {
        /* Only reads what the bus holds: a posted one does nothing else. */
        serve_bus();
        return( 0 );
    }
    if( msg == WM_TIMER && SHORT1FROMMP( mp1 ) == BUS_TIMER ) {
        /* One another program posts only tries earlier, on a lost bus. */
        WinStopTimer( WinQueryAnchorBlock( hwnd ), hwnd, BUS_TIMER );
        if( bus_wait ) rejoin();
        return( 0 );
    }
    if( msg == WM_WRPHOSTNOTE ) {
        /* Of a notification this process watches: another program's post
         * names an id it does not have, or one whose caller hears no more
         * than the host would tell it. */
        note_event( LONGFROMMP( mp1 ), SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ) );
        return( 0 );
    }
    if( msg == WM_WPS_REQUEST ) {
        /* Only the request the pipe's thread left, once. */
        if( !has_pending ) return( 0 );
        has_pending = 0;
        answer_of = carry_out( &pending );
        report( &pending, answer_of );
        DosPostEventSem( done );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The client's end closed, then the instance disconnected: disconnecting
 * first would throw away an answer not read yet (CP Reference,
 * DosDisConnectNPipe). A request's unread rest comes in pieces, each
 * read but the last answering ERROR_MORE_DATA: the reading goes on
 * through them (CI 2026-12-12: it stopped at the first, disconnected, and
 * an oversized request's answer was thrown away when the caller had not
 * read it yet). */
static void until_closed( void )
{
    unsigned char rest[64];
    ULONG         got;
    APIRET        rc;
    while( ( rc = DosRead( pipe, rest, sizeof( rest ), &got ) ) == ERROR_MORE_DATA || ( rc == NO_ERROR && got > 0 ) ) {}
    DosDisConnectNPipe( pipe );
}

/* Whether the pipe's client is the installed shell (WPSHELL /Q), the only
 * program that may stop this one. */
static int from_a_shell( void )
{
    char program[CCHMAXPATH];
    return( WrpQueryPipeClient( pipe, program, sizeof( program ) ) == NO_ERROR
            && stricmp( program, "C:\\WARPINE\\SHELL\\WPSHELL.EXE" ) == 0 );
}

/* The pipe's thread: one request per connection, handed to the main
 * thread, until a stop request. */
static VOID APIENTRY serve( ULONG_PTR unused )
{
    static unsigned char msg[PIPE_BUFFER];
    REQUEST *r = &pending;
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    (void)unused;
    for( ;; ) {
        ULONG got = 0, answer = 0, wrote;
        if( DosConnectNPipe( pipe ) ) break;
        if( recovering ) {
            /* Answered, refused: nobody waits on the recovery window. */
            DosRead( pipe, msg, sizeof( msg ), &got );
            printf( "wpshell: a request refused while the recovery choices wait\n" );
            fflush( stdout );
            DosWrite( pipe, &answer, 4, &wrote );
            until_closed();
            continue;
        }
        while( DosWaitEventSem( ready, SEM_INDEFINITE_WAIT ) == ERROR_INTERRUPT ) {}
        if( !DosRead( pipe, msg, sizeof( msg ), &got ) && parse( msg, got, r ) ) {
            if( r->op == OP_QUIT && !from_a_shell() ) {
                /* Any other program asking the shell to stop: refused
                 * (ADR-0162 addendum 2026-12-11). */
                DosWrite( pipe, &answer, 4, &wrote );
                until_closed();
                continue;
            }
            if( r->op == OP_QUIT ) {
                answer = 1;
                DosWrite( pipe, &answer, 4, &wrote );
                until_closed();
                WinPostMsg( hwnd_shell, WM_QUIT, 0, 0 );
                break;
            }
            ULONG posts;
            DosResetEventSem( done, &posts );
            has_pending = 1;
            if( WinPostMsg( hwnd_shell, WM_WPS_REQUEST, 0, 0 ) ) {
                APIRET rc;
                /* Waited for until the main thread is done with `pending`:
                 * an interrupted wait let the next request overwrite it while
                 * it was carried out (second soundness round). */
                while( ( rc = DosWaitEventSem( done, SEM_INDEFINITE_WAIT ) ) == ERROR_INTERRUPT ) {}
                if( rc == NO_ERROR ) answer = answer_of;
            }
            has_pending = 0;
        }
        DosWrite( pipe, &answer, 4, &wrote );
        until_closed();
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* Every recorded object made or awakened: ADR-0130's records that no
 * process has made yet, and what was queued for the others. */
static ULONG awaken_all( void )
{
    static char keys[65536];
    char       *k;
    ULONG       n = 0;
    if( !key_list( "WrpWPS:Objects", keys, sizeof( keys ) ) ) return( 0 );
    for( k = keys; *k; k += strlen( k ) + 1 ) {
        WPObject *obj = object( strtoul( k, NULL, 16 ) );
        if( obj ) { _wpUnlockObject( obj ); n++; }
    }
    return( n );
}

/* The installed applications (make -C apps install puts each in
 * C:\WARPINE\APPS\<NAME>\<NAME>.EXE) and their titles; an application
 * not listed is titled by its directory's name. */
static const struct { const char *dir, *title; } app_titles[] = {
    { "TEXTEDIT", "Text Editor" },
    { "CONFIG", "System Setup" },
};

static int same_name( const char *a, const char *b )
{
    for( ; *a && *b; a++, b++ ) {
        char x = *a, y = *b;
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 32 );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 32 );
        if( x != y ) return( 0 );
    }
    return( *a == *b );
}

/* A program object in Productivity (<WP_TOOLS>) for every installed
 * application, made or brought up to date at each start (CO_UPDATEIFEXISTS
 * by its object ID, <WARPINE_APP_<NAME>>); how many there are. */
static ULONG app_objects( void )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        found = 1, n = 0, i;
    if( DosFindFirst( APPS_DIR "\\*", &dir, MUST_HAVE_DIRECTORY | FILE_DIRECTORY, &ff, sizeof( ff ), &found, FIL_STANDARD ) ) return( 0 );
    do {
        /* A program whose path does not fit CCHMAXPATH cannot be started:
         * its directory is skipped, never written past a buffer. */
        char        exe[CCHMAXPATH], setup[3 * CCHMAXPATH], id[CCHMAXPATHCOMP + 16];
        const char *title = ff.achName;
        FILESTATUS3 st;
        int         len;
        if( ff.achName[0] == '.' ) continue;
        len = snprintf( exe, sizeof( exe ), APPS_DIR "\\%s\\%s.EXE", ff.achName, ff.achName );
        if( len < 0 || (size_t)len >= sizeof( exe ) ) continue;
        if( DosQueryPathInfo( exe, FIL_STANDARD, &st, sizeof( st ) ) ) continue;
        for( i = 0; i < sizeof( app_titles ) / sizeof( app_titles[0] ); i++ )
            if( same_name( app_titles[i].dir, ff.achName ) ) title = app_titles[i].title;
        len = snprintf( id, sizeof( id ), "<WARPINE_APP_%s>", ff.achName );
        if( len < 0 || (size_t)len >= sizeof( id ) ) continue;
        len = snprintf( setup, sizeof( setup ), "EXENAME=%s;STARTUPDIR=" APPS_DIR "\\%s;OBJECTID=%s", exe, ff.achName, id );
        if( len < 0 || (size_t)len >= sizeof( setup ) ) continue;
        if( WinCreateObject( "WPProgram", (PSZ)title, setup, "<WP_TOOLS>", CO_UPDATEIFEXISTS ) ) n++;
    } while( found = 1, !DosFindNext( dir, &ff, sizeof( ff ), &found ) );
    DosFindClose( dir );
    return( n );
}

/* The program objects of applications no longer installed removed: every
 * object ID <WARPINE_APP_<NAME>> whose C:\WARPINE\APPS\<NAME>\<NAME>.EXE
 * is gone has its object freed (out of its folder and the profile); how
 * many were. A user's own objects never have these IDs. */
#define APP_ID_PREFIX "<WARPINE_APP_"
static ULONG stale_app_objects( void )
{
    static char keys[65536];
    char       *k;
    ULONG       n = 0;
    size_t      prefix = strlen( APP_ID_PREFIX );
    if( !key_list( "WrpWPS:ObjectIDs", keys, sizeof( keys ) ) ) return( 0 );
    for( k = keys; *k; k += strlen( k ) + 1 ) {
        char        name[CCHMAXPATHCOMP], exe[CCHMAXPATH];
        size_t      len = strlen( k );
        FILESTATUS3 st;
        HOBJECT     h;
        WPObject   *obj;
        int         n_exe;
        if( len <= prefix + 1 || strncmp( k, APP_ID_PREFIX, prefix ) != 0 || k[len - 1] != '>' ) continue;
        if( len - prefix - 1 >= sizeof( name ) ) continue;
        memcpy( name, k + prefix, len - prefix - 1 );
        name[len - prefix - 1] = '\0';
        n_exe = snprintf( exe, sizeof( exe ), APPS_DIR "\\%s\\%s.EXE", name, name );
        if( n_exe < 0 || (size_t)n_exe >= sizeof( exe ) ) continue;
        if( !DosQueryPathInfo( exe, FIL_STANDARD, &st, sizeof( st ) ) ) continue;   /* still installed */
        if( !( h = WinQueryObject( k ) ) ) continue;
        if( ( obj = object( h ) ) != 0 ) {
            _wpUnlockObject( obj );
            if( _wpFree( obj ) ) n++;
        } else if( WinDestroyObject( h ) ) {
            n++;
        }
    }
    return( n );
}

/* The packages in C:\WARPINE\APPS (ADR-0165, item 7): a program object
 * each in Productivity, <WARPINE_WAP_<ID>> by its manifest's ID, titled by
 * its name and running the package; the objects of packages no longer
 * there removed first. *made gets how many objects there are, the result
 * how many were removed. */
#define WAP_ID_PREFIX "<WARPINE_WAP_"
#define MAX_PACKAGES  256
static ULONG package_objects( ULONG *made )
{
    static WRPPACKAGE info[MAX_PACKAGES];
    static char           file[MAX_PACKAGES][CCHMAXPATH];
    static char           keys[65536];
    HDIR                  dir = HDIR_CREATE;
    FILEFINDBUF3          ff;
    ULONG                 found = 1, n = 0, removed = 0, i;
    char                 *k;
    size_t                prefix = strlen( WAP_ID_PREFIX );
    *made = 0;
    if( !DosFindFirst( APPS_DIR "\\*.WAP", &dir, FILE_NORMAL | FILE_READONLY | FILE_ARCHIVED, &ff, sizeof( ff ), &found, FIL_STANDARD ) ) {
        do {
            int len = snprintf( file[n], sizeof( file[n] ), APPS_DIR "\\%s", ff.achName );
            if( len < 0 || (size_t)len >= sizeof( file[n] ) ) continue;
            /* A name with a setup string's separator (';', ',', '>' ends
             * an object ID) would add keys of its own: left out (code
             * review 2026-12-06). */
            if( strpbrk( ff.achName, ";,>" ) ) continue;
            /* An input method engine names no program to start. */
            info[n].cb = sizeof( info[n] );
            if( WrpQueryPackage( file[n], &info[n] ) != NO_ERROR || !info[n].szProgram[0] ) continue;
            /* Of two files of one ID the newer version counts (ADR-0232). */
            for( i = 0; i < n && strcmp( info[i].szId, info[n].szId ) != 0; i++ );
            if( i == n ) { n++; continue; }
            if( newer_version( info[n].szVersion, info[i].szVersion ) ) {
                info[i] = info[n];
                strcpy( file[i], file[n] );
            }
        } while( n < MAX_PACKAGES && ( found = 1, !DosFindNext( dir, &ff, sizeof( ff ), &found ) ) );
        DosFindClose( dir );
    }
    /* Objects of packages gone (a user's own objects never have these IDs). */
    if( key_list( "WrpWPS:ObjectIDs", keys, sizeof( keys ) ) ) {
        for( k = keys; *k; k += strlen( k ) + 1 ) {
            size_t    len = strlen( k );
            HOBJECT   h;
            WPObject *obj;
            BOOL      there = FALSE;
            if( len <= prefix + 1 || strncmp( k, WAP_ID_PREFIX, prefix ) != 0 || k[len - 1] != '>' ) continue;
            for( i = 0; i < n && !there; i++ )
                there = strlen( info[i].szId ) == len - prefix - 1 && strncmp( k + prefix, info[i].szId, len - prefix - 1 ) == 0;
            if( there || !( h = WinQueryObject( k ) ) ) continue;
            if( ( obj = object( h ) ) != 0 ) {
                _wpUnlockObject( obj );
                if( _wpFree( obj ) ) removed++;
            } else if( WinDestroyObject( h ) ) {
                removed++;
            }
        }
    }
    /* Objects packages made through org.warpine.Shell (ADR-0170 step 4):
     * a package no longer in APPS takes them along. */
    if( key_list( OWNERS_APP, keys, sizeof( keys ) ) ) {
        for( k = keys; *k; k += strlen( k ) + 1 ) {
            char      owner[CCHMAXPATHCOMP + 1];
            HOBJECT   h;
            WPObject *obj;
            BOOL      there = FALSE;
            if( !PrfQueryProfileString( HINI_USERPROFILE, OWNERS_APP, k, "", owner, sizeof( owner ) ) ) continue;
            for( i = 0; i < n && !there; i++ ) there = strcmp( info[i].szId, owner ) == 0;
            if( there ) continue;
            if( ( h = WinQueryObject( k ) ) != NULLHANDLE ) {
                if( ( obj = object( h ) ) != 0 ) {
                    _wpUnlockObject( obj );
                    if( _wpFree( obj ) ) removed++;
                } else if( WinDestroyObject( h ) ) {
                    removed++;
                }
            }
            PrfWriteProfileString( HINI_USERPROFILE, OWNERS_APP, k, NULL );
        }
    }
    for( i = 0; i < n; i++ ) {
        /* The file types it claims: its data files open with it (ADR-0165
         * addendum), "Open as" lists it. */
        char setup[2 * CCHMAXPATH + 2 * sizeof( info[i].szAssocType ) + 128];
        int  len = snprintf( setup, sizeof( setup ), "EXENAME=%s;OBJECTID=" WAP_ID_PREFIX "%s>;ASSOCTYPE=%s;ASSOCFILTER=%s",
                             file[i], info[i].szId, info[i].szAssocType, info[i].szAssocFilter );
        if( len < 0 || (size_t)len >= sizeof( setup ) ) continue;
        if( WinCreateObject( "WPProgram", (PSZ)info[i].szName, setup, "<WP_TOOLS>", CO_UPDATEIFEXISTS ) ) ( *made )++;
    }
    return( removed );
}

/* WPSHELL /Q: ask the running shell to stop. */
static int stop_shell( void )
{
    unsigned char msg[20] = { OP_QUIT };
    ULONG         answer = 0, got = 0;
    APIRET        rc = DosCallNPipe( WPS_PIPE, msg, sizeof( msg ), &answer, sizeof( answer ), &got, 5000 );
    printf( "wpshell: %s\n", rc == 0 && answer == 1 ? "stopped" : rc == 0 ? "the shell refused" : "no shell answered" );
    return( rc == 0 && answer == 1 ? 0 : 1 );
}

/* WPSHELL /DESKTOP: the session's desktop, made when missing, opened as
 * the screen's background (WPDesktop's wpOpen) and kept awake while the
 * shell runs. */
/* The Task Bar (taskbar.c, ADR-0192). */
HWND  taskbar_open( HAB hab );
ULONG taskbar_height( void );
/* libwps (wpfolder.c): the strip the desktop's view leaves at the top. */
extern void wrp_wps_set_desktop_inset( ULONG top );

static const char *open_desktop( BOOL launchpad )
{
    WPFolder *desk = _wpclsQueryFolder( _WPFolder, "<WP_DESKTOP>", TRUE );
    if( !desk ) return( "no desktop" );
    /* The Trash Bin (ADR-0192): drive C:'s, made on first use, shown on
     * the desktop as a shadow. */
    if( _wpclsQueryFolder( _WPFolder, "<WP_TRASH>", FALSE ) )
        WinCreateObject( "WPShadow", "Trash Bin", "SHADOWID=<WP_TRASH>;OBJECTID=<WARPINE_TRASH_DESKTOP>", "<WP_DESKTOP>",
                         CO_FAILIFEXISTS );
    /* The LaunchPad (ADR-0192): made with a few buttons the first time
     * (the Drives folder made first, so that it has a handle), then opened
     * with the desktop. */
    _wpclsQueryFolder( _WPFolder, "<WP_DRIVES>", FALSE );
    WinCreateObject( "WPLaunchPad", "LaunchPad", "OBJECTS=<WARPINE_APP_TEXTEDIT>,<WP_DRIVES>,<WP_TRASH>;OBJECTID=<WP_LAUNCHPAD>",
                     "<WP_DESKTOP>", CO_FAILIFEXISTS );
    /* The printer: Warpine's PDF printer. */
    WinCreateObject( "WPPrinter", "Printer", "OBJECTID=<WP_PRINTER>", "<WP_OS2SYS>", CO_FAILIFEXISTS );
    if( launchpad ) {
        /* Opened through the class library: in the shell's own process,
         * WinOpenObject changes only the records. */
        WPObject *lp = _wpclsQueryObject( _WPObject, WinQueryObject( "<WP_LAUNCHPAD>" ) );
        if( lp ) {
            _wpViewObject( lp, NULLHANDLE, OPEN_DEFAULT, 0 );
            _wpUnlockObject( lp );
        }
    }
    return( _wpOpen( desk, NULLHANDLE, OPEN_DEFAULT, 0 ) ? "the desktop open" : "the desktop not opened" );
}

int main( int argc, char **argv )
{
    HAB  hab;
    HMQ  hmq;
    QMSG qmsg;
    TID  tid;
    ULONG made, apps, packages, removed;
    const char *on_bus, *shown = "no desktop asked for", *restored = "no session restored", *archived = "no archives";
    BOOL desktop;
    APIRET rc;
    if( argc > 1 && ( strcmp( argv[1], "/Q" ) == 0 || strcmp( argv[1], "/q" ) == 0 ) ) return( stop_shell() );
    if( argc > 2 && stricmp( argv[1], "/RESTORE" ) == 0 ) return( session_set_restore( argv[2] ) );
    desktop = argc > 1 && ( strcmp( argv[1], "/DESKTOP" ) == 0 || strcmp( argv[1], "/desktop" ) == 0 );
    rc = DosCreateNPipe( WPS_PIPE, &pipe, NP_ACCESS_DUPLEX, NP_WAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1,
                         PIPE_BUFFER, PIPE_BUFFER, 0 );
    if( rc ) {
        if( rc == ERROR_PIPE_BUSY ) printf( "wpshell: another Workplace Shell serves this session\n" );
        else printf( "wpshell: cannot serve %s (error %lu)\n", WPS_PIPE, (unsigned long)rc );
        return( 1 );
    }
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    DosCreateEventSem( NULL, &done, 0, FALSE );
    DosCreateEventSem( NULL, &ready, 0, FALSE );
    recovering = desktop;
    if( DosCreateThread( &tid, serve, 0, 0, 65536 ) ) {
        printf( "wpshell: cannot serve\n" );
        return( 1 );
    }
    /* The desktop's archives (round eight S7): a profile put back first,
     * then the session's desktop starts with the colours System Setup
     * saved (ADR-0204 decision 5). */
    if( desktop ) archived = recovery_start( hab );
    recovering = 0;
    if( desktop ) wrp_apply_saved_colors();
    DosCreateEventSem( NULL, &note_wake, 0, FALSE );
    DosCreateMutexSem( NULL, &note_lock, 0, FALSE );
    WinRegisterClass( hab, SHELL_CLASS, shell_proc, 0, 0 );
    WinRegisterClass( hab, NOTE_CLASS, note_proc, CS_SIZEREDRAW, sizeof( PVOID ) );
    WinRegisterClass( hab, CHOOSER_CLASS, chooser_proc, CS_SIZEREDRAW, sizeof( PVOID ) );
    hwnd_shell = WinCreateWindow( HWND_OBJECT, SHELL_CLASS, "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    /* The SDK's classes, before any record names one: an object whose
     * class is not registered yet comes back as its nearest parent the
     * library knows (the Drives folder as a plain folder, 2026-12-14). */
    somEnvironmentNew();
    WPTransientNewClass( WPTransient_MajorVersion, WPTransient_MinorVersion );
    WPDrivesNewClass( WPDrives_MajorVersion, WPDrives_MinorVersion );
    WPDiskNewClass( WPDisk_MajorVersion, WPDisk_MinorVersion );
    WPRootFolderNewClass( WPRootFolder_MajorVersion, WPRootFolder_MinorVersion );
    WPProgramNewClass( WPProgram_MajorVersion, WPProgram_MinorVersion );
    WPShadowNewClass( WPShadow_MajorVersion, WPShadow_MinorVersion );
    WPDesktopNewClass( WPDesktop_MajorVersion, WPDesktop_MinorVersion );
    WPTrashBinNewClass( WPTrashBin_MajorVersion, WPTrashBin_MinorVersion );
    WPLaunchPadNewClass( WPLaunchPad_MajorVersion, WPLaunchPad_MinorVersion );
    WPPrinterNewClass( WPPrinter_MajorVersion, WPPrinter_MinorVersion );
    made = awaken_all();
    removed = stale_app_objects();
    apps = app_objects();
    removed += package_objects( &packages );
    if( !hwnd_shell || DosCreateThread( &tid, host_notes, 0, 0, 65536 ) ) {
        printf( "wpshell: cannot serve\n" );
        return( 1 );
    }
    DosPostEventSem( ready );
    on_bus = join_bus();
    if( desktop ) {
        int i, launchpad = 1;
        /* /NOLAUNCHPAD: the LaunchPad stays closed (the tests' desktops). */
        int bar = 1;
        for( i = 2; i < argc; i++ ) if( stricmp( argv[i], "/NOLAUNCHPAD" ) == 0 ) launchpad = 0;
        /* /NOTASKBAR: no Task Bar (the tests' desktops). With one, the
         * desktop's view is laid out below it. */
        for( i = 2; i < argc; i++ ) if( stricmp( argv[i], "/NOTASKBAR" ) == 0 ) bar = 0;
        if( bar ) wrp_wps_set_desktop_inset( taskbar_height() );
        shown = open_desktop( launchpad );
        if( bar && !taskbar_open( hab ) ) shown = "the desktop open, no Task Bar";
        /* The programs open at the last Shut down (ADR-0199). */
        restored = session_restore( HWND_DESKTOP );
    }
    {
        int i;
        for( i = 1; i < argc; i++ ) {
            if( stricmp( argv[i], "/COLORPALETTE" ) == 0 ) palette_open( hab, FALSE );
            if( stricmp( argv[i], "/WALLPAPERPALETTE" ) == 0 ) palette_open( hab, TRUE );
        }
    }
    printf( "wpshell: serving %s, %lu objects awake, %lu applications, %lu packages, %lu removed, %s, %s, %s, %s\n", WPS_PIPE, (unsigned long)made,
            (unsigned long)apps, (unsigned long)packages, (unsigned long)removed, on_bus, shown, restored, archived );
    fflush( stdout );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    DosClose( pipe );
    WrpBusClose( bus );
    WinDestroyWindow( hwnd_shell );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "wpshell: stopped\n" );
    return( 0 );
}
