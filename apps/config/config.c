/* SPDX-License-Identifier: GPL-3.0-or-later
 * apps/config/config.c - System Setup, Warpine's configuration program
 * (ADR-0204): a notebook of five pages.
 * - Drives: the session's drives, their labels and file systems; drives D: to Z: are
 *   mapped on the host (`warpine --settings map-drive`), never here.
 * - Country: the country code and code page, saved in C:\CONFIG.SYS as
 *   COUNTRY= and CODEPAGE= lines for the programs started afterwards;
 *   the country also given to the running ones (WrpSetSessionCountry).
 * - Colours: the main system colours, applied to the session
 *   (WinSetSysColors), saved in the user profile for the next one
 *   (../common/syscolors.h), or reset to Warp 3's.
 * - Screen: the desktop size, and how the host changes it and sound.
 * - Packages: each .WAP in C:\WARPINE\APPS, and its manifest's
 *   [permissions], read through the package's path.
 *
 * CONFIG /PAGE DRIVES|COUNTRY|COLORS|SCREEN|PACKAGES|KEYBOARD|POINTER opens on a page;
 * CONFIG /LIST prints what the pages show and ends; CONFIG /APPLY applies
 * the saved colours first (what the Workplace Shell's desktop does when a
 * session starts). */
#define INCL_DOS
#define INCL_WIN
#include <os2.h>
#include <os2/warpine.h>
#include <ctype.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "config.h"
#include "syscolors.h"
#include "pointer.h"

#define APP_TITLE    "System Setup"
#define CLIENT_CLASS "WrpConfig"
#define CONFIG_SYS   "C:\\CONFIG.SYS"
#define CONFIG_SYS_NEW "C:\\CONFIG.NEW"
#define APPS_DIR     "C:\\WARPINE\\APPS"
#define MAX_CONFIG   (256 * 1024)
#define MAX_MANIFEST (64 * 1024)
#define MAX_PACKAGES 64
#define FIRST_DRIVE  2 /* C: */
#define DRIVES       26

static HWND frame, client, notebook;

/* The colours the Colours page shows, in its rows. */
static const struct { LONG index; const char *name; } colors[IDD_COLOR_ROWS] = {
    { SYSCLR_BACKGROUND,       "Desktop background:" },
    { SYSCLR_WINDOW,           "Window:" },
    { SYSCLR_WINDOWTEXT,       "Window text:" },
    { SYSCLR_ACTIVETITLE,      "Active title bar:" },
    { SYSCLR_INACTIVETITLE,    "Inactive title bar:" },
    { SYSCLR_DIALOGBACKGROUND, "Dialog background:" },
};

/* The pages, in the notebook's order. */
static const struct { ULONG id; const char *tab; const char *name; } pages[] = {
    { ID_PAGE_DRIVES,   "Drives",   "DRIVES" },
    { ID_PAGE_COUNTRY,  "Country",  "COUNTRY" },
    { ID_PAGE_COLORS,   "Colours",  "COLORS" },
    { ID_PAGE_SCREEN,   "Screen",   "SCREEN" },
    { ID_PAGE_PACKAGES, "Packages", "PACKAGES" },
    { ID_PAGE_KEYBOARD, "Keyboard", "KEYBOARD" },
    { ID_PAGE_POINTER,  "Pointer",  "POINTER" },
};

/* The keyboard layouts Warpine has tables for, by the names DEVINFO and
 * KEYB take (a code, with its subcountry where it has one; the code alone
 * names its first). `kbd_layout.rs`'s test holds this list to its own. */
static const struct { const char *name; const char *country; } layouts[] = {
    /* layouts:begin */
    { "US", "United States" }, { "UK166", "United Kingdom" }, { "GR", "Germany" }, { "FR189", "France" },
    { "SP", "Spain" }, { "IT141", "Italy" }, { "SV", "Sweden" }, { "SG", "Switzerland (German)" },
    { "SU", "Finland" }, { "DK", "Denmark" }, { "NO", "Norway" }, { "NL", "Netherlands" },
    { "BE", "Belgium" }, { "PO", "Portugal" }, { "SF", "Switzerland (French)" }, { "LA", "Latin America" },
    { "BR", "Brazil" }, { "CZ", "Czech Republic" }, { "SK", "Slovakia" }, { "HU", "Hungary" },
    { "HR", "Croatia" }, { "SL", "Slovenia" }, { "PL214", "Poland" }, { "PL457", "Poland (programmer)" },
    { "RO", "Romania" },
    /* layouts:end */
};
#define N_LAYOUTS (sizeof( layouts ) / sizeof( layouts[0] ))
#define DEFAULT_LAYOUT "US"
#define LAYOUT_NAME_MAX 16
#define N_PAGES (sizeof( pages ) / sizeof( pages[0] ))

/* ---- the facts the pages show ---- */

/* Drive d's (0 for A:) label, empty without one; FALSE for no drive. */
static BOOL drive_label( ULONG d, char *label, size_t cb )
{
    ULONG  cur, map;
    FSINFO fi;
    if( DosQueryCurrentDisk( &cur, &map ) || !( map & ( 1UL << d ) ) ) return( FALSE );
    label[0] = 0;
    if( DosQueryFSInfo( d + 1, FSIL_VOLSER, &fi, sizeof( fi ) ) == NO_ERROR )
        snprintf( label, cb, "%.*s", (int)fi.vol.cch, fi.vol.szVolLabel );
    return( TRUE );
}

/* Drive `d`'s file system (DosQueryFSAttach's FSQBUFFER2): "HPFS" for a
 * host directory, "WAP" for a package; empty if it has none. */
static void drive_fs( ULONG d, char *fs, size_t cb )
{
    char        device[3] = { (char)( 'A' + d ), ':', 0 };
    ULONG       buf[64];
    ULONG       len = sizeof( buf );
    PFSQBUFFER2 q = (PFSQBUFFER2)buf;
    fs[0] = 0;
    if( DosQueryFSAttach( device, 0, FSAIL_QUERYNAME, q, &len ) == NO_ERROR
        && offsetof( FSQBUFFER2, szName ) + q->cbName + 1UL + q->cbFSDName < len )
        snprintf( fs, cb, "%.*s", (int)q->cbFSDName, (char *)q->szName + q->cbName + 1 );
}

/* The country code and code page programs started now get. */
static void country_now( ULONG *country, ULONG *codepage )
{
    COUNTRYCODE cc = { 0, 0 };
    COUNTRYINFO ci;
    ULONG       cb = 0;
    *country = 0;
    *codepage = 0;
    if( DosQueryCtryInfo( sizeof( ci ), &cc, &ci, &cb ) == NO_ERROR ) {
        *country = ci.country;
        *codepage = ci.codepage;
    }
}

/* Read file path whole (at most max bytes) into a new NUL-terminated
 * buffer; NULL when it cannot be read. */
static char *read_file( const char *path, ULONG max, ULONG *len )
{
    HFILE       hf;
    ULONG       action, got = 0;
    FILESTATUS3 fs;
    char       *buf;
    *len = 0;
    if( DosOpen( (PCSZ)path, &hf, &action, 0, 0, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) ) return( NULL );
    if( DosQueryFileInfo( hf, FIL_STANDARD, &fs, sizeof( fs ) ) || fs.cbFile > max
        || !( buf = malloc( fs.cbFile + 1 ) ) ) {
        DosClose( hf );
        return( NULL );
    }
    /* Read whole, or not at all (code review 2026-12-16: a short read
     * was taken as the file's text, and a save wrote that back). */
    if( fs.cbFile && ( DosRead( hf, buf, fs.cbFile, &got ) || got != fs.cbFile ) ) {
        DosClose( hf );
        free( buf );
        return( NULL );
    }
    DosClose( hf );
    buf[got] = 0;
    *len = got;
    return( buf );
}

/* Write len bytes of text to path, replacing it. */
static APIRET write_file( const char *path, const char *text, ULONG len )
{
    HFILE  hf;
    ULONG  action, done = 0;
    APIRET rc = DosOpen( (PCSZ)path, &hf, &action, 0, FILE_NORMAL,
                         OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                         OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL );
    if( rc ) return( rc );
    if( len ) rc = DosWrite( hf, text, len, &done );
    DosClose( hf );
    return( rc ? rc : ( done == len ? NO_ERROR : ERROR_DISK_FULL ) );
}

/* Whether line (len bytes) is a `keyword=` statement, case and leading
 * blanks ignored. */
static BOOL is_statement( const char *line, size_t len, const char *keyword )
{
    size_t k = strlen( keyword ), i = 0;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( len - i <= k ) return( FALSE );
    if( strnicmp( line + i, keyword, k ) ) return( FALSE );
    i += k;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    return( i < len && line[i] == '=' );
}

/* The code page of a CODEPAGE= line (len bytes at line) other than
 * primary: its first when that is another, else its second (the Command
 * Reference's CODEPAGE=ppp,sss); 0 for none (round nine S1: System Setup
 * wrote one code page, losing a second). */
static ULONG other_codepage( const char *line, ULONG len, ULONG primary )
{
    ULONG i = 0, cp[2] = { 0, 0 }, n;
    while( i < len && line[i] != '=' ) i++;
    for( n = 0; n < 2 && i < len; n++ ) {
        i++;
        while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
        while( i < len && line[i] >= '0' && line[i] <= '9' && cp[n] < 100000 ) cp[n] = cp[n] * 10 + (ULONG)( line[i++] - '0' );
        while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
        if( i >= len || line[i] != ',' ) break;
    }
    if( cp[0] && cp[0] != primary && cp[0] <= 65535 ) return( cp[0] );
    if( cp[1] && cp[1] != primary && cp[1] <= 65535 ) return( cp[1] );
    return( 0 );
}

/* What a save changes in CONFIG.SYS: `gone` says whether a line (with
 * its line end) is dropped, and may take what it needs from it; `tail`
 * writes the new statements (at most TAIL_MAX bytes) and returns their
 * length. */
#define TAIL_MAX 160
typedef struct {
    BOOL  (*gone)( const char *line, size_t len, void *ctx );
    ULONG (*tail)( char *out, void *ctx );
    void   *ctx;
} CONFIGCHANGE;

/* Rewrite CONFIG.SYS: the lines `gone` drops left out, the rest kept as
 * they were, `tail`'s statements at the end. A CONFIG.SYS that exists but
 * cannot be read whole (past MAX_CONFIG, or a failed read) is left alone,
 * and the new one is written beside it before it takes its place, so a
 * failed write never leaves half of one (code review 2026-12-16). */
static APIRET rewrite_config( const CONFIGCHANGE *change )
{
    ULONG       len, at = 0, i;
    char       *old = read_file( CONFIG_SYS, MAX_CONFIG, &len );
    char       *out;
    FILESTATUS3 fs;
    APIRET      rc;
    if( !old && DosQueryPathInfo( (PCSZ)CONFIG_SYS, FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR ) return( ERROR_BUFFER_OVERFLOW );
    if( !( out = malloc( len + TAIL_MAX + 2 ) ) ) { free( old ); return( ERROR_NOT_ENOUGH_MEMORY ); }
    for( i = 0; old && i < len; ) {
        ULONG end = i;
        while( end < len && old[end] != '\n' ) end++;
        if( end < len ) end++;
        if( !change->gone( old + i, end - i, change->ctx ) ) {
            memcpy( out + at, old + i, end - i );
            at += end - i;
        }
        i = end;
    }
    if( at && out[at - 1] != '\n' ) { out[at++] = '\r'; out[at++] = '\n'; }
    at += change->tail( out + at, change->ctx );
    /* A failed write leaves no new file; a failed move keeps it, as the
     * old one may be gone by then. */
    rc = write_file( CONFIG_SYS_NEW, out, at );
    if( rc != NO_ERROR ) DosDelete( (PCSZ)CONFIG_SYS_NEW );
    else {
        DosDelete( (PCSZ)CONFIG_SYS );
        rc = DosMove( (PCSZ)CONFIG_SYS_NEW, (PCSZ)CONFIG_SYS );
    }
    free( out );
    free( old );
    return( rc );
}

typedef struct { ULONG country, codepage, second; } COUNTRYCHANGE;

static BOOL country_gone( const char *line, size_t len, void *ctx )
{
    COUNTRYCHANGE *c = ctx;
    if( is_statement( line, len, "CODEPAGE" ) ) {
        c->second = other_codepage( line, len, c->codepage );
        return( TRUE );
    }
    return( is_statement( line, len, "COUNTRY" ) );
}

static ULONG country_tail( char *out, void *ctx )
{
    COUNTRYCHANGE *c = ctx;
    ULONG at = (ULONG)snprintf( out, 128, "COUNTRY=%03lu,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nCODEPAGE=%lu",
                                (unsigned long)c->country, (unsigned long)c->codepage );
    if( c->second ) at += (ULONG)snprintf( out + at, 16, ",%lu", (unsigned long)c->second );
    at += (ULONG)snprintf( out + at, 4, "\r\n" );
    return( at );
}

/* Save country and codepage in CONFIG.SYS: its COUNTRY= and CODEPAGE=
 * lines replaced (the Command Reference's forms, COUNTRY=nnn,path and
 * CODEPAGE=ppp, a second code page of the old line kept as sss). */
static APIRET save_country( ULONG country, ULONG codepage )
{
    COUNTRYCHANGE c = { country, codepage, 0 };
    CONFIGCHANGE  change = { country_gone, country_tail, &c };
    return( rewrite_config( &change ) );
}

/* The layout name of a keyboard DEVINFO statement (DEVINFO=KBD,name,file,
 * the Command Reference's form) into name, upper-cased; FALSE for another
 * line or another device's. */
static BOOL devinfo_keyboard( const char *line, size_t len, char *name, size_t cb )
{
    size_t i = 0, n = 0;
    if( !is_statement( line, len, "DEVINFO" ) ) return( FALSE );
    while( i < len && line[i] != '=' ) i++;
    i++;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( len - i < 3 || strnicmp( line + i, "KBD", 3 ) ) return( FALSE );
    i += 3;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( i < len && line[i] != ',' && line[i] != '\r' && line[i] != '\n' ) return( FALSE );
    if( i < len && line[i] == ',' ) i++;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    while( i < len && n + 1 < cb && isalnum( (unsigned char)line[i] ) ) name[n++] = (char)toupper( (unsigned char)line[i++] );
    if( cb ) name[n] = 0;
    return( TRUE );
}

/* The layout programs started now get: CONFIG.SYS's last keyboard
 * DEVINFO statement's, else the default. */
static void keyboard_now( char *name, size_t cb )
{
    ULONG len, i;
    char *text = read_file( CONFIG_SYS, MAX_CONFIG, &len );
    char  found[LAYOUT_NAME_MAX];
    snprintf( name, cb, "%s", DEFAULT_LAYOUT );
    for( i = 0; text && i < len; ) {
        ULONG end = i;
        while( end < len && text[end] != '\n' ) end++;
        if( end < len ) end++;
        if( devinfo_keyboard( text + i, end - i, found, sizeof( found ) ) && found[0] ) snprintf( name, cb, "%s", found );
        i = end;
    }
    free( text );
}

/* The layout typed names, as its list has it (upper case; a code alone
 * is its first layout's code); NULL for one Warpine has no table for. */
static const char *known_layout( const char *typed, char *name, size_t cb )
{
    size_t i, n = 0, letters;
    while( *typed == ' ' ) typed++;
    while( typed[n] && typed[n] != ' ' && n + 1 < cb ) { name[n] = (char)toupper( (unsigned char)typed[n] ); n++; }
    name[n] = 0;
    for( i = 0; i < N_LAYOUTS; i++ ) if( !strcmp( name, layouts[i].name ) ) return( name );
    for( i = 0; i < N_LAYOUTS; i++ ) {
        for( letters = 0; isalpha( (unsigned char)layouts[i].name[letters] ); letters++ ) {}
        if( n == letters && !strncmp( name, layouts[i].name, letters ) ) return( name );
    }
    return( NULL );
}

static BOOL keyboard_gone( const char *line, size_t len, void *ctx )
{
    char name[LAYOUT_NAME_MAX];
    (void)ctx;
    return( devinfo_keyboard( line, len, name, sizeof( name ) ) );
}

static ULONG keyboard_tail( char *out, void *ctx )
{
    return( (ULONG)snprintf( out, TAIL_MAX, "DEVINFO=KBD,%s,C:\\OS2\\KEYBOARD.DCP\r\n", (const char *)ctx ) );
}

/* Save the keyboard layout in CONFIG.SYS: its keyboard DEVINFO statements
 * replaced by one, other devices' kept. */
static APIRET save_keyboard( const char *name )
{
    CONFIGCHANGE change = { keyboard_gone, keyboard_tail, (void *)name };
    return( rewrite_config( &change ) );
}

/* The [permissions] lines of package wap's manifest, one per line, into
 * buf; "(none)" without the table. */
static void package_permissions( const char *wap, char *buf, size_t cb )
{
    char  path[CCHMAXPATH + 16];
    ULONG len;
    char *text, *line;
    BOOL  in = FALSE;
    size_t at = 0;
    buf[0] = 0;
    snprintf( path, sizeof( path ), "%s\\WAP.TOML", wap );
    if( !( text = read_file( path, MAX_MANIFEST, &len ) ) ) {
        snprintf( buf, cb, "(its manifest cannot be read)" );
        return;
    }
    for( line = strtok( text, "\r\n" ); line; line = strtok( NULL, "\r\n" ) ) {
        while( *line == ' ' || *line == '\t' ) line++;
        if( *line == '[' ) { in = !strncmp( line, "[permissions]", 13 ); continue; }
        if( in && *line && *line != '#' && at + strlen( line ) + 3 < cb ) {
            at += (size_t)snprintf( buf + at, cb - at, "%s\r\n", line );
        }
    }
    if( !at ) snprintf( buf, cb, "(none: no files, no network, no devices)" );
    free( text );
}

/* After buf's text, one per line: package wap's dangerous grants (ADR-0211
 * decision 5), and what the user changed of its grants (decision 4: the
 * overrides of the host's settings and the files granted through the file
 * portal), with how they are changed. */
static void package_user_grants( const char *wap, char *buf, size_t cb )
{
    static char grants[32768];
    APIRET      rc;
    char       *line;
    size_t      at = strlen( buf );
    BOOL        changed = FALSE;
    rc = WrpQueryPackageGrants( (PCSZ)wap, (PSZ)grants, sizeof( grants ) );
    /* Never silently nothing: a package whose list does not fit may have
     * dangerous grants (code review of ADR-0211's group A). */
    if( rc == ERROR_BUFFER_OVERFLOW && at + 80 < cb ) snprintf( buf + at, cb - at, "! Its grants are too many to list here.\r\n" );
    if( rc || !grants[0] ) return;
    /* Its dangerous grants first (decision 5), marked. */
    for( line = strtok( grants, "\n" ); line; line = strtok( NULL, "\n" ) ) {
        if( !strncmp( line, "dangerous ", 10 ) ) {
            if( at + strlen( line ) + 8 < cb ) at += (size_t)snprintf( buf + at, cb - at, "! Dangerous: %s\r\n", line + 10 );
            continue;
        }
        if( !changed && at + 64 < cb ) at += (size_t)snprintf( buf + at, cb - at, "Changed by the user:\r\n" );
        changed = TRUE;
        if( at + strlen( line ) + 8 < cb ) at += (size_t)snprintf( buf + at, cb - at, "  %s\r\n", line );
    }
    if( changed && at + 80 < cb ) snprintf( buf + at, cb - at, "(warpine --settings deny-grant, allow-grant, forget-grant)\r\n" );
}

/* The packages in C:\WARPINE\APPS: their paths into paths (at most max). */
static ULONG find_packages( char paths[][CCHMAXPATH], ULONG max )
{
    HDIR         hdir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        n = 1, found = 0;
    if( DosFindFirst( (PCSZ)APPS_DIR "\\*.WAP", &hdir, FILE_NORMAL | FILE_READONLY, &ff, sizeof( ff ), &n, FIL_STANDARD ) )
        return( 0 );
    do {
        if( found < max ) snprintf( paths[found++], CCHMAXPATH, "%s\\%s", APPS_DIR, ff.achName );
        n = 1;
    } while( DosFindNext( hdir, &ff, sizeof( ff ), &n ) == NO_ERROR );
    DosFindClose( hdir );
    return( found );
}

/* ---- the pages ---- */

static void set_text( HWND page, ULONG id, const char *text )
{
    WinSetWindowText( WinWindowFromID( page, id ), (PCSZ)text );
}

static ULONG number_of( HWND page, ULONG id, int base, BOOL *ok )
{
    char  text[32];
    char *end;
    unsigned long v;
    WinQueryWindowText( WinWindowFromID( page, id ), sizeof( text ), (PCH)text );
    v = strtoul( text, &end, base );
    *ok = text[0] && !*end;
    return( (ULONG)v );
}

static void fill_drives( HWND page )
{
    HWND  list = WinWindowFromID( page, IDD_DRIVE_LIST );
    ULONG d;
    char  label[16], fs[16], line[64];
    for( d = FIRST_DRIVE; d < DRIVES; d++ ) {
        if( !drive_label( d, label, sizeof( label ) ) ) continue;
        drive_fs( d, fs, sizeof( fs ) );
        snprintf( line, sizeof( line ), "%c:   %-12s %s", (char)( 'A' + d ), label[0] ? label : "(no label)", fs );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
}

/* What the host's settings keep C:\CONFIG.SYS from deciding (ADR-0225):
 * what is saved here then waits until they no longer do. */
static const char *host_decides( void )
{
    switch( WrpQueryHostLocale() & ( WRP_HOST_COUNTRY | WRP_HOST_CODEPAGE ) ) {
    case WRP_HOST_COUNTRY:                     return( "country" );
    case WRP_HOST_CODEPAGE:                    return( "code page" );
    case WRP_HOST_COUNTRY | WRP_HOST_CODEPAGE: return( "country and code page" );
    default:                                   return( NULL );
    }
}

static void fill_country( HWND page )
{
    ULONG country, codepage;
    char  text[64];
    country_now( &country, &codepage );
    snprintf( text, sizeof( text ), "%lu", (unsigned long)country );
    set_text( page, IDD_COUNTRY, text );
    snprintf( text, sizeof( text ), "%lu", (unsigned long)codepage );
    set_text( page, IDD_CODEPAGE, text );
    if( host_decides() ) {
        snprintf( text, sizeof( text ), "The host's settings decide the %s.", host_decides() );
        set_text( page, IDD_COUNTRY_STATUS, text );
        printf( "config: %s\n", text );
    }
}

/* A row of the Keyboard page's list: a layout's name and its country or
 * region, each in a column of its own. */
typedef struct {
    RECORDCORE core;
    PSZ        name;
    PSZ        country;
} LAYOUTRECORD;
#define WM_LAYOUT_PICKED     ( WM_USER + 1 )
#define LAYOUT_NAME_WIDTH    70
#define LAYOUT_COUNTRY_WIDTH 260

static void fill_keyboard( HWND page )
{
    HWND            list = WinWindowFromID( page, IDD_KEYBOARD_LIST );
    ULONG           i;
    char            name[LAYOUT_NAME_MAX];
    PFIELDINFO      first, f;
    FIELDINFOINSERT fii;
    CNRINFO         ci;
    LAYOUTRECORD   *records, *r;
    RECORDINSERT    ri;
    keyboard_now( name, sizeof( name ) );
    set_text( page, IDD_KEYBOARD, name );

    first = f = (PFIELDINFO)WinSendMsg( list, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT( 2 ), 0 );
    if( !first ) return;
    f->flData = CFA_STRING | CFA_SEPARATOR | CFA_FIREADONLY;
    f->flTitle = CFA_LEFT | CFA_FITITLEREADONLY;
    f->pTitleData = "Layout";
    f->offStruct = FIELDOFFSET( LAYOUTRECORD, name );
    f->cxWidth = LAYOUT_NAME_WIDTH;
    f = f->pNextFieldInfo;
    f->flData = CFA_STRING | CFA_FIREADONLY;
    f->flTitle = CFA_LEFT | CFA_FITITLEREADONLY;
    f->pTitleData = "Country or region";
    f->offStruct = FIELDOFFSET( LAYOUTRECORD, country );
    f->cxWidth = LAYOUT_COUNTRY_WIDTH;
    memset( &fii, 0, sizeof( fii ) );
    fii.cb = sizeof( fii );
    fii.pFieldInfoOrder = (PFIELDINFO)CMA_END;
    fii.fInvalidateFieldInfo = TRUE;
    fii.cFieldInfoInsert = 2;
    WinSendMsg( list, CM_INSERTDETAILFIELDINFO, MPFROMP( first ), MPFROMP( &fii ) );
    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = CV_DETAIL | CA_DETAILSVIEWTITLES | CA_TITLESEPARATOR;
    WinSendMsg( list, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );

    records = r = (LAYOUTRECORD *)WinSendMsg( list, CM_ALLOCRECORD, MPFROMLONG( sizeof( LAYOUTRECORD ) - sizeof( RECORDCORE ) ),
                                               MPFROMSHORT( N_LAYOUTS ) );
    if( !records ) return;
    for( i = 0; i < N_LAYOUTS && r; i++ ) {
        r->name = r->core.pszIcon = r->core.pszText = r->core.pszName = r->core.pszTree = (PSZ)layouts[i].name;
        r->country = (PSZ)layouts[i].country;
        r = (LAYOUTRECORD *)r->core.preccNextRecord;
    }
    memset( &ri, 0, sizeof( ri ) );
    ri.cb = sizeof( ri );
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.fInvalidateRecord = TRUE;
    ri.zOrder = CMA_TOP;
    ri.cRecordsInsert = N_LAYOUTS;
    WinSendMsg( list, CM_INSERTRECORD, MPFROMP( records ), MPFROMP( &ri ) );
}

static void fill_pointer( HWND page )
{
    char text[16];
    snprintf( text, sizeof( text ), "%ld", (long)WinQuerySysValue( HWND_DESKTOP, SV_DBLCLKTIME ) );
    set_text( page, IDD_POINTER_DBLCLK, text );
    WinSendDlgItemMsg( page, IDD_POINTER_SWAP, BM_SETCHECK,
                       MPFROMSHORT( WinQuerySysValue( HWND_DESKTOP, SV_SWAPBUTTON ) ? 1 : 0 ), 0 );
}

static void fill_colors( HWND page )
{
    ULONG i;
    char  text[16];
    for( i = 0; i < IDD_COLOR_ROWS; i++ ) {
        set_text( page, IDD_COLOR_LABEL + i, colors[i].name );
        snprintf( text, sizeof( text ), "%06lX", (unsigned long)( WinQuerySysColor( HWND_DESKTOP, colors[i].index, 0 ) & 0xFFFFFF ) );
        set_text( page, IDD_COLOR_FIRST + i, text );
    }
}

static void fill_screen( HWND page )
{
    char text[64];
    snprintf( text, sizeof( text ), "The desktop is %ld x %ld pels.",
              (long)WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ), (long)WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) );
    set_text( page, IDD_SCREEN_SIZE, text );
}

static char package_paths[MAX_PACKAGES][CCHMAXPATH];
static ULONG package_count;

static void fill_packages( HWND page )
{
    HWND  list = WinWindowFromID( page, IDD_PACKAGE_LIST );
    ULONG i;
    package_count = find_packages( package_paths, MAX_PACKAGES );
    for( i = 0; i < package_count; i++ ) {
        WRPPACKAGEINFO info;
        char line[400];
        if( WrpQueryPackageInfo( (PCSZ)package_paths[i], &info ) == NO_ERROR )
            snprintf( line, sizeof( line ), "%s (%s %s)", info.szName, info.szId, info.szVersion );
        else
            snprintf( line, sizeof( line ), "%s (not a valid package)", strrchr( package_paths[i], '\\' ) + 1 );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
    if( !package_count ) WinSetWindowText( WinWindowFromID( page, IDD_PACKAGE_PERMS ), (PCSZ)"No packages are installed." );
    else WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
}

/* Apply the Colours page's values to the session: FALSE when one is no
 * RRGGBB value (its row named in the status line). */
static BOOL apply_colors( HWND page )
{
    LONG  pairs[IDD_COLOR_ROWS * 2];
    ULONG i;
    for( i = 0; i < IDD_COLOR_ROWS; i++ ) {
        BOOL  ok;
        ULONG rgb = number_of( page, IDD_COLOR_FIRST + i, 16, &ok );
        if( !ok || rgb > 0xFFFFFF ) {
            char text[80];
            snprintf( text, sizeof( text ), "%s is no RRGGBB value.", colors[i].name );
            set_text( page, IDD_COLOR_STATUS, text );
            return( FALSE );
        }
        pairs[i * 2] = colors[i].index;
        pairs[i * 2 + 1] = (LONG)rgb;
    }
    return( WinSetSysColors( HWND_DESKTOP, 0, LCOLF_INDRGB, 0, IDD_COLOR_ROWS * 2, pairs ) );
}

static MRESULT EXPENTRY PageProc( HWND page, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_INITDLG:
        switch( WinQueryWindowUShort( page, QWS_ID ) ) {
        case ID_PAGE_DRIVES:   fill_drives( page ); break;
        case ID_PAGE_COUNTRY:  fill_country( page ); break;
        case ID_PAGE_COLORS:   fill_colors( page ); break;
        case ID_PAGE_SCREEN:   fill_screen( page ); break;
        case ID_PAGE_PACKAGES: fill_packages( page ); break;
        case ID_PAGE_KEYBOARD: fill_keyboard( page ); break;
        case ID_PAGE_POINTER:  fill_pointer( page ); break;
        }
        return( (MRESULT)FALSE );
    case WM_LAYOUT_PICKED:
        /* Posted by the list's notification: the field is set once the
         * container has finished its own handling of the click. */
        set_text( page, IDD_KEYBOARD, (const char *)PVOIDFROMMP( mp1 ) );
        return( 0 );
    case WM_CONTROL:
        /* An entry field selects its text as it gets the focus, so what is
         * typed replaces it. */
        if( SHORT2FROMMP( mp1 ) == EN_SETFOCUS )
            WinSendMsg( HWNDFROMMP( mp2 ), EM_SETSEL, MPFROM2SHORT( 0, 0x7FFF ), 0 );
        /* Enter or a double click on a row saves its layout. */
        if( SHORT1FROMMP( mp1 ) == IDD_KEYBOARD_LIST && SHORT2FROMMP( mp1 ) == CN_ENTER ) {
            WinPostMsg( page, WM_COMMAND, MPFROMSHORT( IDD_KEYBOARD_SAVE ), MPFROM2SHORT( CMDSRC_OTHER, FALSE ) );
            return( 0 );
        }
        /* A row selected in the layouts' list names its layout. */
        if( SHORT1FROMMP( mp1 ) == IDD_KEYBOARD_LIST && SHORT2FROMMP( mp1 ) == CN_EMPHASIS ) {
            PNOTIFYRECORDEMPHASIS e = (PNOTIFYRECORDEMPHASIS)PVOIDFROMMP( mp2 );
            LAYOUTRECORD *r = !e || !( e->fEmphasisMask & CRA_SELECTED ) ? NULL
                : (LAYOUTRECORD *)WinSendMsg( e->hwndCnr, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ), MPFROMSHORT( CRA_SELECTED ) );
            if( r && (LONG_PTR)r != -1 ) WinPostMsg( page, WM_LAYOUT_PICKED, MPFROMP( r->name ), 0 );
            return( 0 );
        }
        if( SHORT1FROMMP( mp1 ) == IDD_PACKAGE_LIST && SHORT2FROMMP( mp1 ) == LN_SELECT ) {
            SHORT i = SHORT1FROMMR( WinSendMsg( HWNDFROMMP( mp2 ), LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            static char perms[4096];
            if( i >= 0 && (ULONG)i < package_count ) {
                package_permissions( package_paths[i], perms, sizeof( perms ) );
                package_user_grants( package_paths[i], perms, sizeof( perms ) );
                set_text( page, IDD_PACKAGE_PERMS, perms );
            }
        }
        return( 0 );
    case WM_COMMAND:
        switch( SHORT1FROMMP( mp1 ) ) {
        case IDD_COUNTRY_SAVE: {
            BOOL   ok1, ok2;
            ULONG  country = number_of( page, IDD_COUNTRY, 10, &ok1 );
            ULONG  codepage = number_of( page, IDD_CODEPAGE, 10, &ok2 );
            char   text[96];
            APIRET rc;
            if( !ok1 || !ok2 || !country || country > 999 || !codepage || codepage > 65535 ) {
                set_text( page, IDD_COUNTRY_STATUS, "The country code or the code page is no number." );
            } else if( ( rc = save_country( country, codepage ) ) != NO_ERROR ) {
                snprintf( text, sizeof( text ), "CONFIG.SYS could not be written (error %lu).", (unsigned long)rc );
                set_text( page, IDD_COUNTRY_STATUS, text );
                printf( "config: country not saved (%lu)\n", (unsigned long)rc );
            } else {
                /* The running programs take the country now; the code
                 * page only those started afterwards (round nine S6). */
                WrpSetSessionCountry( country );
                if( host_decides() ) snprintf( text, sizeof( text ), "Saved, but the host's settings decide the %s.", host_decides() );
                else snprintf( text, sizeof( text ), "Saved: country %lu, code page %lu.", (unsigned long)country, (unsigned long)codepage );
                set_text( page, IDD_COUNTRY_STATUS, text );
                printf( "config: saved country %lu codepage %lu\n", (unsigned long)country, (unsigned long)codepage );
            }
            return( 0 );
        }
        case IDD_KEYBOARD_SAVE: {
            char   typed[32], name[LAYOUT_NAME_MAX], text[96];
            APIRET rc;
            WinQueryWindowText( WinWindowFromID( page, IDD_KEYBOARD ), sizeof( typed ), (PCH)typed );
            if( !known_layout( typed, name, sizeof( name ) ) ) {
                set_text( page, IDD_KEYBOARD_STATUS, "Warpine has no such layout." );
                printf( "config: keyboard not saved (no such layout)\n" );
            } else if( ( rc = save_keyboard( name ) ) != NO_ERROR ) {
                snprintf( text, sizeof( text ), "CONFIG.SYS could not be written (error %lu).", (unsigned long)rc );
                set_text( page, IDD_KEYBOARD_STATUS, text );
                printf( "config: keyboard not saved (%lu)\n", (unsigned long)rc );
            } else {
                snprintf( text, sizeof( text ), "Saved: layout %s, for the programs started afterwards.", name );
                set_text( page, IDD_KEYBOARD_STATUS, text );
                set_text( page, IDD_KEYBOARD, name );
                printf( "config: saved keyboard %s\n", name );
            }
            return( 0 );
        }
        case IDD_POINTER_SAVE: {
            BOOL  ok;
            ULONG ms = number_of( page, IDD_POINTER_DBLCLK, 10, &ok );
            BOOL  swap = (BOOL)LONGFROMMR( WinSendDlgItemMsg( page, IDD_POINTER_SWAP, BM_QUERYCHECK, 0, 0 ) );
            char  text[96];
            if( !ok || ms < WRP_DBLCLK_MIN || ms > WRP_DBLCLK_MAX ) {
                set_text( page, IDD_POINTER_STATUS, "The double-click time is no number from 100 to 5000." );
                printf( "config: pointer not saved (the double-click time)\n" );
            } else if( !wrp_save_pointer( swap, (LONG)ms ) ) {
                set_text( page, IDD_POINTER_STATUS, "The settings could not be saved." );
                printf( "config: pointer not saved\n" );
            } else {
                snprintf( text, sizeof( text ), "Saved: double clicks within %lu ms, buttons %s.", (unsigned long)ms,
                          swap ? "swapped" : "not swapped" );
                set_text( page, IDD_POINTER_STATUS, text );
                printf( "config: saved pointer swap %d double-click %lu\n", swap ? 1 : 0, (unsigned long)ms );
            }
            return( 0 );
        }
        case IDD_COLOR_APPLY:
            if( apply_colors( page ) ) set_text( page, IDD_COLOR_STATUS, "Applied to this session." );
            return( 0 );
        case IDD_COLOR_SAVE:
            if( !apply_colors( page ) ) return( 0 );
            if( wrp_save_colors() ) {
                set_text( page, IDD_COLOR_STATUS, "Applied, and saved for the next sessions." );
                printf( "config: colours saved\n" );
            } else {
                set_text( page, IDD_COLOR_STATUS, "The colours could not be saved." );
            }
            return( 0 );
        case IDD_COLOR_RESET:
            WinSetSysColors( HWND_DESKTOP, LCOL_RESET, LCOLF_INDRGB, 0, 0, NULL );
            wrp_forget_colors();
            fill_colors( page );
            set_text( page, IDD_COLOR_STATUS, "Warp 3's colours, for this session and the next." );
            return( 0 );
        }
        return( 0 );
    }
    return( WinDefDlgProc( page, msg, mp1, mp2 ) );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_SIZE:
        if( notebook ) WinSetWindowPos( notebook, NULLHANDLE, 0, 0, SHORT1FROMMP( mp2 ), SHORT2FROMMP( mp2 ), SWP_MOVE | SWP_SIZE );
        return( 0 );
    case WM_ERASEBACKGROUND:
        return( (MRESULT)TRUE );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* ---- CONFIG /LIST ---- */

static void list_facts( void )
{
    ULONG d, country, codepage, i;
    char  label[16], fs[16];
    static char perms[4096];
    for( d = FIRST_DRIVE; d < DRIVES; d++ )
        if( drive_label( d, label, sizeof( label ) ) ) {
            drive_fs( d, fs, sizeof( fs ) );
            printf( "config: drive %c: %s (%s)\n", (char)( 'A' + d ), label, fs );
        }
    country_now( &country, &codepage );
    printf( "config: country %lu codepage %lu\n", (unsigned long)country, (unsigned long)codepage );
    keyboard_now( label, sizeof( label ) );
    printf( "config: keyboard %s\n", label );
    printf( "config: pointer swap %ld double-click %ld\n", (long)WinQuerySysValue( HWND_DESKTOP, SV_SWAPBUTTON ),
            (long)WinQuerySysValue( HWND_DESKTOP, SV_DBLCLKTIME ) );
    printf( "config: desktop %ldx%ld\n", (long)WinQuerySysValue( HWND_DESKTOP, SV_CXSCREEN ),
            (long)WinQuerySysValue( HWND_DESKTOP, SV_CYSCREEN ) );
    printf( "config: colours %s\n", wrp_saved_colors( NULL ) ? "saved" : "not saved" );
    for( i = 0; i < IDD_COLOR_ROWS; i++ )
        printf( "config: colour %ld %06lX\n", (long)colors[i].index,
                (unsigned long)( WinQuerySysColor( HWND_DESKTOP, colors[i].index, 0 ) & 0xFFFFFF ) );
    package_count = find_packages( package_paths, MAX_PACKAGES );
    for( i = 0; i < package_count; i++ ) {
        WRPPACKAGEINFO info;
        char *line;
        if( WrpQueryPackageInfo( (PCSZ)package_paths[i], &info ) ) continue;
        printf( "config: package %s\n", info.szId );
        package_permissions( package_paths[i], perms, sizeof( perms ) );
        package_user_grants( package_paths[i], perms, sizeof( perms ) );
        for( line = strtok( perms, "\r\n" ); line; line = strtok( NULL, "\r\n" ) ) printf( "config:   %s\n", line );
    }
}

int main( int argc, char **argv )
{
    HAB   hab;
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX | FCF_TASKLIST;
    ULONG i, first = 0, page_ids[N_PAGES];
    BOOL  list = FALSE;
    int   a;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    for( a = 1; a < argc; a++ ) {
        if( !stricmp( argv[a], "/APPLY" ) ) wrp_apply_saved_colors();
        else if( !stricmp( argv[a], "/LIST" ) ) list = TRUE;
        else if( !stricmp( argv[a], "/PAGE" ) && a + 1 < argc ) {
            a++;
            for( i = 0; i < N_PAGES; i++ ) if( !stricmp( argv[a], pages[i].name ) ) first = i;
        }
    }
    if( list ) {
        list_facts();
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return( 0 );
    }
    WinRegisterClass( hab, CLIENT_CLASS, ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, CLIENT_CLASS, APP_TITLE, 0, NULLHANDLE, ID_CONFIG, &client );
    if( !frame ) return( 1 );
    {
        HPOINTER icon = WrpLoadIcon( (PCSZ)"preferences-system", 0 );
        if( icon ) WinSendMsg( frame, WM_SETICON, MPFROMLONG( icon ), 0 );
    }
    WinSetWindowPos( frame, HWND_TOP, 80, 80, 540, 380, SWP_MOVE | SWP_SIZE );
    {
        RECTL r;
        WinQueryWindowRect( client, &r );
        notebook = WinCreateWindow( client, WC_NOTEBOOK, "", WS_VISIBLE | BKS_TABBEDDIALOG, 0, 0, r.xRight, r.yTop,
                                    client, HWND_TOP, 1, NULL, NULL );
    }
    for( i = 0; i < N_PAGES; i++ ) {
        HWND page;
        page_ids[i] = (ULONG)LONGFROMMR( WinSendMsg( notebook, BKM_INSERTPAGE, 0, MPFROM2SHORT( BKA_MAJOR | BKA_AUTOPAGESIZE, BKA_LAST ) ) );
        page = WinLoadDlg( notebook, notebook, PageProc, NULLHANDLE, pages[i].id, NULL );
        WinSendMsg( notebook, BKM_SETPAGEWINDOWHWND, MPFROMLONG( page_ids[i] ), MPFROMHWND( page ) );
        WinSendMsg( notebook, BKM_SETTABTEXT, MPFROMLONG( page_ids[i] ), MPFROMP( pages[i].tab ) );
    }
    WinSendMsg( notebook, BKM_TURNTOPAGE, MPFROMLONG( page_ids[first] ), 0 );
    WinShowWindow( frame, TRUE );
    WinSetActiveWindow( HWND_DESKTOP, frame );
    {
        /* The page's first field takes the keys. */
        HWND page = (HWND)LONGFROMMR( WinSendMsg( notebook, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG( page_ids[first] ), 0 ) );
        HWND field = WinEnumDlgItem( page, 0, EDI_FIRSTTABITEM );
        if( field ) WinSetFocus( HWND_DESKTOP, field );
    }

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( 0 );
}
