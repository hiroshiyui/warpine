/* SPDX-License-Identifier: GPL-3.0-or-later
 * apps/config/config.c - System Setup, Warpine's configuration program
 * (ADR-0204): a notebook of eight pages.
 * - Drives: the session's drives, their labels and file systems; drives D: to Z: are
 *   mapped on the host (`warpine --settings map-drive`), never here.
 * - Language: the language and the region, two choices (ADR-0233), the
 *   code page, and the single aspects a user has otherwise; saved in
 *   C:\CONFIG.SYS (SET LANG=, COUNTRY=, CODEPAGE=, SET LC_...=) for the
 *   programs started afterwards, and the formats given to the running
 *   ones (WrpSetSessionLocale).
 * - Colours: the main system colours, applied to the session
 *   (WinSetSysColors), saved in the user profile for the next one
 *   (../common/syscolors.h), or reset to Warp 3's.
 * - Screen: the desktop size, and how the host changes it and sound.
 * - Packages: each .WAP in C:\WARPINE\APPS, and its manifest's
 *   [permissions], read through the package's path.
 * - Input: the input methods used, in their order, and the keys that go to
 *   the next, saved in the user profile and applied to the session at once;
 *   what an engine learned deleted (ADR-0215 stage 5).
 *
 * CONFIG /PAGE DRIVES|LANGUAGE|COLORS|SCREEN|PACKAGES|KEYBOARD|POINTER|INPUT
 * opens on a page;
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
#include "../common/texts.h"
#include "syscolors.h"
#include "pointer.h"
#include "../common/pkgversion.h"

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

/* What is printed is in English, for the scripts that read it, whatever
 * the user's language (ADR-0237): a text for either. */
static const char *say( BOOL printed, int text )
{
    return( printed ? app_english[text] : app_text( text ) );
}

/* The text whose English is `english`, a row of the tables below. */
static const char *shown_name( const char *english )
{
    int i;
    for( i = 1; i < T_END; i++ ) if( !strcmp( app_english[i], english ) ) return( app_text( i ) );
    return( english );
}

/* The colours the Colours page shows, in its rows. */
static const struct { LONG index; int name; } colors[IDD_COLOR_ROWS] = {
    { SYSCLR_BACKGROUND,       T_COLOR_BACKGROUND },
    { SYSCLR_WINDOW,           T_COLOR_WINDOW },
    { SYSCLR_WINDOWTEXT,       T_COLOR_TEXT },
    { SYSCLR_ACTIVETITLE,      T_COLOR_ACTIVE },
    { SYSCLR_INACTIVETITLE,    T_COLOR_INACTIVE },
    { SYSCLR_DIALOGBACKGROUND, T_COLOR_DIALOG },
};

/* The pages, in the notebook's order: the text on the tab, the name /PAGE
 * takes. */
static const struct { ULONG id; int tab; const char *name; } pages[] = {
    { ID_PAGE_DRIVES,   T_TAB_DRIVES, "DRIVES" },
    { ID_PAGE_LOCALE,   T_TAB_LANGUAGE, "LANGUAGE" },
    { ID_PAGE_COLORS,   T_TAB_COLORS, "COLORS" },
    { ID_PAGE_SCREEN,   T_TAB_SCREEN, "SCREEN" },
    { ID_PAGE_PACKAGES, T_TAB_PACKAGES, "PACKAGES" },
    { ID_PAGE_KEYBOARD, T_TAB_KEYBOARD, "KEYBOARD" },
    { ID_PAGE_POINTER,  T_TAB_POINTER, "POINTER" },
    { ID_PAGE_INPUT,    T_TAB_INPUT, "INPUT" },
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
#define TAIL_MAX 1024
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

/* ---- the user's locale (ADR-0233) ---- */

#define LOCALE_MAX 32

typedef struct { const char *locale, *name; } LANGUAGE;
static const LANGUAGE languages[] = {
    { "be_BY", "Belarusian" },            { "bs_BA", "Bosnian" },           { "bg_BG", "Bulgarian" },
    { "zh_CN", "Chinese (China)" },       { "zh_HK", "Chinese (Hong Kong)" }, { "zh_TW", "Chinese (Taiwan)" },
    { "hr_HR", "Croatian" },              { "cs_CZ", "Czech" },             { "da_DK", "Danish" },
    { "nl_NL", "Dutch" },                 { "en_AU", "English (Australia)" }, { "en_GB", "English (United Kingdom)" },
    { "en_US", "English (United States)" }, { "fi_FI", "Finnish" },         { "fr_FR", "French" },
    { "fr_CA", "French (Canada)" },       { "de_DE", "German" },            { "de_AT", "German (Austria)" },
    { "de_CH", "German (Switzerland)" },  { "el_GR", "Greek" },             { "hu_HU", "Hungarian" },
    { "is_IS", "Icelandic" },             { "it_IT", "Italian" },           { "ja_JP", "Japanese" },
    { "ko_KR", "Korean" },                { "mk_MK", "Macedonian" },        { "nb_NO", "Norwegian" },
    { "pl_PL", "Polish" },                { "pt_BR", "Portuguese (Brazil)" }, { "pt_PT", "Portuguese (Portugal)" },
    { "ro_RO", "Romanian" },              { "ru_RU", "Russian" },           { "sr_RS", "Serbian" },
    { "sk_SK", "Slovak" },                { "sl_SI", "Slovenian" },         { "es_MX", "Spanish (Mexico)" },
    { "es_ES", "Spanish (Spain)" },       { "sv_SE", "Swedish" },           { "tr_TR", "Turkish" },
    { "uk_UA", "Ukrainian" }
};
#define N_LANGUAGES ( sizeof( languages ) / sizeof( languages[0] ) )

/* The regions Warpine has formats for: OS/2's country code, the locale the
 * formats are named after, and whether the code alone means this one
 * (settings/locale_names.rs has the same list; a test compares them). */
typedef struct { ULONG country; const char *locale, *name; BOOL first; } REGION;
static const REGION regions[] = {
    { 3, "es_AR", "Argentina", FALSE },      { 61, "en_AU", "Australia", TRUE },   { 43, "de_AT", "Austria", TRUE },
    { 375, "be_BY", "Belarus", TRUE },       { 32, "nl_BE", "Belgium", TRUE },     { 38, "bs_BA", "Bosnia and Herzegovina", FALSE },
    { 55, "pt_BR", "Brazil", TRUE },         { 359, "bg_BG", "Bulgaria", TRUE },   { 2, "en_CA", "Canada", TRUE },
    { 3, "es_CL", "Chile", FALSE },          { 86, "zh_CN", "China", TRUE },       { 3, "es_CO", "Colombia", FALSE },
    { 38, "hr_HR", "Croatia", TRUE },        { 42, "cs_CZ", "Czech Republic", TRUE }, { 45, "da_DK", "Denmark", TRUE },
    { 358, "fi_FI", "Finland", TRUE },       { 33, "fr_FR", "France", TRUE },      { 49, "de_DE", "Germany", TRUE },
    { 30, "el_GR", "Greece", TRUE },         { 852, "zh_HK", "Hong Kong", TRUE },  { 36, "hu_HU", "Hungary", TRUE },
    { 354, "is_IS", "Iceland", TRUE },       { 91, "en_IN", "India", TRUE },       { 44, "en_IE", "Ireland", FALSE },
    { 39, "it_IT", "Italy", TRUE },          { 81, "ja_JP", "Japan", TRUE },       { 7, "kk_KZ", "Kazakhstan", FALSE },
    { 853, "zh_MO", "Macau", TRUE },         { 3, "es_MX", "Mexico", TRUE },       { 31, "nl_NL", "Netherlands", TRUE },
    { 64, "en_NZ", "New Zealand", TRUE },    { 38, "mk_MK", "North Macedonia", FALSE }, { 47, "nb_NO", "Norway", TRUE },
    { 3, "es_PE", "Peru", FALSE },           { 48, "pl_PL", "Poland", TRUE },      { 351, "pt_PT", "Portugal", TRUE },
    { 40, "ro_RO", "Romania", TRUE },        { 7, "ru_RU", "Russia", TRUE },       { 38, "sr_RS", "Serbia", FALSE },
    { 86, "en_SG", "Singapore", FALSE },     { 42, "sk_SK", "Slovakia", FALSE },   { 38, "sl_SI", "Slovenia", FALSE },
    { 82, "ko_KR", "South Korea", TRUE },    { 34, "es_ES", "Spain", TRUE },       { 46, "sv_SE", "Sweden", TRUE },
    { 41, "de_CH", "Switzerland", TRUE },    { 88, "zh_TW", "Taiwan", TRUE },      { 90, "tr_TR", "Turkey", TRUE },
    { 380, "uk_UA", "Ukraine", TRUE },       { 44, "en_GB", "United Kingdom", TRUE }, { 1, "en_US", "United States", TRUE },
    { 3, "es_VE", "Venezuela", FALSE }
};
#define N_REGIONS ( sizeof( regions ) / sizeof( regions[0] ) )

/* Other languages with formats of their own in a region (the same list as
 * the loader's too). */
static const struct { const char *language, *territory; } also_spoken[] = {
    { "fr", "CA" }, { "fr", "BE" }, { "fr", "CH" }, { "it", "CH" }, { "zh", "SG" }, { "ru", "KZ" }, { "sv", "FI" }, { "nn", "NO" }, { "no", "NO" }
};

/* Where the language ends and the territory starts in the lists' locales. */
#define TERRITORY 3

/* The aspects a user may set alone, in the dialog's order: a region's
 * first. */
#define REGIONAL_ASPECTS 3
#define MONEY 1
static const char *const aspect_names[ASPECTS] = { "LC_TIME", "LC_MONETARY", "LC_NUMERIC", "LC_COLLATE", "LC_CTYPE" };

/* The languages after the first that Warpine reads (ADR-0236); the page
 * shows NEXT_LANGUAGES of them, and those behind them are kept. */
#define MAX_NEXT 7

/* What CONFIG.SYS says of the locale; "" and 0 for what it does not. A
 * region is a country code and a row of `regions` (NULL for a code without
 * formats here). An aspect is "" where it is the region's or the
 * language's. */
typedef struct {
    char          language[LOCALE_MAX];
    char          next[MAX_NEXT][LOCALE_MAX];
    ULONG         country;
    const REGION *region;
    char          aspect[ASPECTS][LOCALE_MAX];
    ULONG         codepage, second;
} LOCALES;
static LOCALES chosen;

/* Where the value of line's `SET name=value` begins; 0 for another line. */
static size_t set_line( const char *line, size_t len, const char *name )
{
    size_t i = 0, k = strlen( name );
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( len - i < 4 || strnicmp( line + i, "SET", 3 ) || ( line[i + 3] != ' ' && line[i + 3] != '\t' ) ) return( 0 );
    i += 4;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( len - i <= k || strnicmp( line + i, name, k ) ) return( 0 );
    i += k;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    if( i >= len || line[i] != '=' ) return( 0 );
    i++;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    return( i );
}

/* The locale's name at line[*at], without its code set or modifier. */
static void locale_name( const char *line, size_t len, size_t *at, char *out )
{
    size_t i = *at, n = 0;
    for( ; i < len && n < LOCALE_MAX - 1 && ( isalnum( (unsigned char)line[i] ) || line[i] == '_' || line[i] == '-' ); i++ )
        out[n++] = line[i] == '-' ? '_' : line[i];
    out[n] = 0;
    *at = i;
}

/* The locale of line's `SET name=value`; FALSE for another line. */
static BOOL set_locale_line( const char *line, size_t len, const char *name, char *out )
{
    size_t i = set_line( line, len, name );
    if( !i ) return( FALSE );
    locale_name( line, len, &i, out );
    return( TRUE );
}

/* The languages after the first, without gaps, the first one, or one
 * named twice. */
static void tidy_next( LOCALES *l )
{
    ULONG i, k, n = 0;
    for( i = 0; i < MAX_NEXT; i++ ) {
        BOOL again = !l->next[i][0] || !strcmp( l->next[i], l->language );
        for( k = 0; k < n; k++ ) if( !strcmp( l->next[k], l->next[i] ) ) again = TRUE;
        if( !again ) memmove( l->next[n++], l->next[i], LOCALE_MAX );
    }
    for( ; n < MAX_NEXT; n++ ) l->next[n][0] = 0;
}

/* The languages of line's `SET LANGUAGE=zh_TW:ja_JP`, when it is one. */
static void set_language_list( const char *line, size_t len, char next[][LOCALE_MAX] )
{
    size_t i = set_line( line, len, "LANGUAGE" );
    ULONG  n = 0;
    if( !i ) return;
    memset( next, 0, ( MAX_NEXT + 1 ) * LOCALE_MAX );
    while( i < len && line[i] != '\r' && line[i] != '\n' && n <= MAX_NEXT ) {
        locale_name( line, len, &i, next[n] );
        while( i < len && line[i] != ':' && line[i] != '\r' && line[i] != '\n' ) i++;
        if( i < len && line[i] == ':' ) i++;
        if( next[n][0] ) n++;
    }
}

/* The number after line's `=`. */
static ULONG statement_number( const char *line, size_t len )
{
    size_t i = 0;
    ULONG  n = 0;
    while( i < len && line[i] != '=' ) i++;
    i++;
    while( i < len && ( line[i] == ' ' || line[i] == '\t' ) ) i++;
    while( i < len && line[i] >= '0' && line[i] <= '9' && n < 100000 ) n = n * 10 + (ULONG)( line[i++] - '0' );
    return( n );
}

/* The locale region's formats are named after, for a reader of `language`:
 * as the loader names it. */
static void region_locale( const REGION *region, const char *language, char *out )
{
    ULONG i;
    strcpy( out, region->locale );
    for( i = 0; i < sizeof( also_spoken ) / sizeof( also_spoken[0] ); i++ )
        if( !strcmp( also_spoken[i].territory, region->locale + TERRITORY ) && !strncmp( also_spoken[i].language, language, 2 )
            && ( language[2] == '_' || !language[2] ) ) memcpy( out, language, 2 );
}

/* Which region CONFIG.SYS means: the country code's first, or another of
 * that code when the money is there, as that is where the user lives. */
static void read_region( LOCALES *l )
{
    const REGION *first = NULL;
    ULONG         a, k;
    for( k = 0; k < N_REGIONS; k++ ) if( regions[k].country == l->country && regions[k].first ) first = &regions[k];
    l->region = first;
    if( first && strlen( l->aspect[MONEY] ) > TERRITORY )
        for( k = 0; k < N_REGIONS; k++ )
            if( regions[k].country == l->country && !strcmp( regions[k].locale + TERRITORY, l->aspect[MONEY] + TERRITORY ) ) l->region = &regions[k];
    if( l->region != first )
        for( a = 0; a < REGIONAL_ASPECTS; a++ ) if( !l->aspect[a][0] ) region_locale( first, l->language, l->aspect[a] );
}

static void read_locales( LOCALES *l )
{
    ULONG  len, i, a;
    char  *text = read_file( CONFIG_SYS, MAX_CONFIG, &len );
    char   listed[MAX_NEXT + 1][LOCALE_MAX] = { "" };
    char   lang[LOCALE_MAX] = "", messages[LOCALE_MAX] = "", all[LOCALE_MAX] = "", regional[LOCALE_MAX];
    memset( l, 0, sizeof( *l ) );
    for( i = 0; text && i < len; ) {
        ULONG       end = i;
        const char *line = text + i;
        while( end < len && text[end] != '\n' ) end++;
        if( is_statement( line, end - i, "COUNTRY" ) ) l->country = statement_number( line, end - i );
        if( is_statement( line, end - i, "CODEPAGE" ) ) {
            l->codepage = statement_number( line, end - i );
            l->second = other_codepage( line, end - i, l->codepage );
        }
        set_locale_line( line, end - i, "LANG", lang );
        set_locale_line( line, end - i, "LC_MESSAGES", messages );
        set_locale_line( line, end - i, "LC_ALL", all );
        set_language_list( line, end - i, listed );
        for( a = 0; a < ASPECTS; a++ ) set_locale_line( line, end - i, aspect_names[a], l->aspect[a] );
        i = end + 1;
    }
    free( text );
    if( l->country > 999 ) l->country = 0;
    strcpy( l->language, all[0] ? all : messages[0] ? messages : lang[0] ? lang : listed[0] );
    /* The first is the list's own first, or stands before it. */
    for( i = a = 0; i <= MAX_NEXT && a < MAX_NEXT; i++ ) if( strcmp( listed[i], l->language ) ) strcpy( l->next[a++], listed[i] );
    tidy_next( l );
    if( all[0] ) for( a = 0; a < ASPECTS; a++ ) strcpy( l->aspect[a], all );
    read_region( l );
    for( a = 0; a < ASPECTS; a++ ) {
        BOOL of_region = a < REGIONAL_ASPECTS && l->region;
        /* LANG= decides what nothing else does; it is the language's here
         * unless LC_MESSAGES= named another. */
        if( !l->aspect[a][0] && !of_region && ( lang[0] || messages[0] ) && strcmp( lang, l->language ) ) strcpy( l->aspect[a], lang );
        if( of_region ) region_locale( l->region, l->language, regional );
        else strcpy( regional, l->language );
        if( !strcmp( l->aspect[a], regional ) ) l->aspect[a][0] = 0;
    }
}

/* Whether Warpine knows the locale: CONFIG.SYS may name one it does not,
 * which the session's calls refuse. */
static BOOL is_known( const char *locale )
{
    COUNTRYINFO ci;
    char        text[LOCALE_MAX + 8];
    snprintf( text, sizeof( text ), "LANG=%s", locale );
    return( locale[0] && WrpQueryLocaleInfo( (PCSZ)text, 0, &ci, sizeof( ci ) ) == NO_ERROR );
}

/* What WrpSetSessionLocale takes for l. */
static void locale_text( const LOCALES *l, char *out, size_t cb )
{
    size_t at = 0;
    ULONG  a;
    out[0] = 0;
    if( l->region ) at += (size_t)snprintf( out, cb, "COUNTRY=%s", l->region->locale + TERRITORY );
    else if( l->country ) at += (size_t)snprintf( out, cb, "COUNTRY=%lu", (unsigned long)l->country );
    if( is_known( l->language ) && at < cb ) at += (size_t)snprintf( out + at, cb - at, "%sLANG=%s", at ? ";" : "", l->language );
    if( l->next[0][0] && at < cb ) {
        size_t before = at, listed;
        at += (size_t)snprintf( out + at, cb - at, "%sLANGUAGE=", at ? ";" : "" );
        listed = at;
        for( a = 0; a <= MAX_NEXT && at < cb; a++ ) {
            const char *name = a ? l->next[a - 1] : l->language;
            if( is_known( name ) ) at += (size_t)snprintf( out + at, cb - at, "%s%s", at > listed ? ":" : "", name );
        }
        if( at == listed && before < cb ) out[at = before] = 0;
    }
    for( a = 0; a < ASPECTS && at < cb; a++ )
        if( is_known( l->aspect[a] ) ) at += (size_t)snprintf( out + at, cb - at, "%s%s=%s", at ? ";" : "", aspect_names[a], l->aspect[a] );
}

/* The lines the page writes itself, so that none is left to say something
 * else. */
static BOOL locale_gone( const char *line, size_t len, void *ctx )
{
    char  value[LOCALE_MAX];
    ULONG a;
    (void)ctx;
    for( a = 0; a < ASPECTS; a++ ) if( set_locale_line( line, len, aspect_names[a], value ) ) return( TRUE );
    return( is_statement( line, len, "COUNTRY" ) || is_statement( line, len, "CODEPAGE" ) || set_locale_line( line, len, "LANG", value )
            || set_line( line, len, "LANGUAGE" ) || set_locale_line( line, len, "LC_ALL", value ) || set_locale_line( line, len, "LC_MESSAGES", value ) );
}

static ULONG locale_tail( char *out, void *ctx )
{
    const LOCALES *l = ctx;
    ULONG at = 0, a;
    char  regional[LOCALE_MAX] = "";
    out[0] = 0;
    if( l->country ) at += (ULONG)snprintf( out + at, TAIL_MAX - at, "COUNTRY=%03lu,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\n", (unsigned long)l->country );
    if( l->codepage && l->second ) at += (ULONG)snprintf( out + at, TAIL_MAX - at, "CODEPAGE=%lu,%lu\r\n", (unsigned long)l->codepage, (unsigned long)l->second );
    else if( l->codepage ) at += (ULONG)snprintf( out + at, TAIL_MAX - at, "CODEPAGE=%lu\r\n", (unsigned long)l->codepage );
    if( l->language[0] ) at += (ULONG)snprintf( out + at, TAIL_MAX - at, "SET LANG=%s\r\n", l->language );
    if( l->next[0][0] ) {
        at += (ULONG)snprintf( out + at, TAIL_MAX - at, "SET LANGUAGE=%s", l->language );
        for( a = 0; a < MAX_NEXT && l->next[a][0]; a++ )
            at += (ULONG)snprintf( out + at, TAIL_MAX - at, "%s%s", a || l->language[0] ? ":" : "", l->next[a] );
        at += (ULONG)snprintf( out + at, TAIL_MAX - at, "\r\n" );
    }
    /* A region that shares its country code is told by the aspects. */
    if( l->region && !l->region->first ) region_locale( l->region, l->language, regional );
    for( a = 0; a < ASPECTS; a++ ) {
        const char *value = l->aspect[a][0] ? l->aspect[a] : a < REGIONAL_ASPECTS ? regional : "";
        if( value[0] ) at += (ULONG)snprintf( out + at, TAIL_MAX - at, "SET %s=%s\r\n", aspect_names[a], value );
    }
    return( at );
}

/* Save l in CONFIG.SYS, its lines replaced (the Command Reference's forms,
 * COUNTRY=nnn,path and CODEPAGE=ppp,sss, a second code page kept). */
static APIRET save_locales( LOCALES *l )
{
    CONFIGCHANGE change = { locale_gone, locale_tail, l };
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

/* The room for a package's grants on its page, and as much for its
 * manifest's lines. */
#define RIGHTS_MAX 4096

/* The [permissions] lines of package wap's manifest, one per line, into
 * buf; "(none)" without the table. */
static void package_permissions( const char *wap, char *buf, size_t cb, BOOL printed )
{
    char  path[CCHMAXPATH + 16];
    ULONG len;
    char *text, *line;
    BOOL  in = FALSE;
    size_t at = 0;
    buf[0] = 0;
    snprintf( path, sizeof( path ), "%s\\WAP.TOML", wap );
    if( !( text = read_file( path, MAX_MANIFEST, &len ) ) ) {
        snprintf( buf, cb, "%s", say( printed, T_NO_MANIFEST ) );
        return;
    }
    for( line = strtok( text, "\r\n" ); line; line = strtok( NULL, "\r\n" ) ) {
        while( *line == ' ' || *line == '\t' ) line++;
        if( *line == '[' ) { in = !strncmp( line, "[permissions]", 13 ); continue; }
        if( in && *line && *line != '#' && at + strlen( line ) + 3 < cb ) {
            at += (size_t)snprintf( buf + at, cb - at, "%s\r\n", line );
        }
    }
    if( !at ) snprintf( buf, cb, "%s", say( printed, T_NO_PERMISSIONS ) );
    free( text );
}

/* Into buf, one per line: package wap's dangerous grants (ADR-0211
 * decision 5), and what the user changed of its grants (decision 4: the
 * overrides of the host's settings and the files granted through the file
 * portal), with how they are changed. */
static void package_user_grants( const char *wap, char *buf, size_t cb, BOOL printed )
{
    static char grants[32768];
    APIRET      rc;
    char       *line;
    size_t      at = 0;
    BOOL        changed = FALSE;
    buf[0] = 0;
    rc = WrpQueryPackageGrants( (PCSZ)wap, (PSZ)grants, sizeof( grants ) );
    /* Never silently nothing: a package whose list does not fit may have
     * dangerous grants (code review of ADR-0211's group A). */
    if( rc == ERROR_BUFFER_OVERFLOW ) snprintf( buf, cb, "%s\r\n", say( printed, T_TOO_MANY_GRANTS ) );
    if( rc || !grants[0] ) return;
    /* Its dangerous grants first (decision 5), marked. */
    for( line = strtok( grants, "\n" ); line; line = strtok( NULL, "\n" ) ) {
        if( !strncmp( line, "dangerous ", 10 ) ) {
            /* Room for one more line is kept, to say that some are left out. */
            if( at + strlen( line ) + 2 * TEXT_MAX >= cb ) {
                snprintf( buf + at, cb - at, "%s\r\n", say( printed, T_TOO_MANY_GRANTS ) );
                return;
            }
            at += (size_t)snprintf( buf + at, cb - at, say( printed, T_DANGEROUS ), line + 10 );
            at += (size_t)snprintf( buf + at, cb - at, "\r\n" );
            continue;
        }
        if( !changed && at + TEXT_MAX < cb ) at += (size_t)snprintf( buf + at, cb - at, "%s\r\n", say( printed, T_CHANGED_GRANTS ) );
        changed = TRUE;
        if( at + strlen( line ) + 8 < cb ) at += (size_t)snprintf( buf + at, cb - at, "  %s\r\n", line );
    }
    if( changed && at + 80 < cb ) snprintf( buf + at, cb - at, "(warpine --settings deny-grant, allow-grant, forget-grant)\r\n" );
}

/* What package wap may do, into buf: its manifest's lines, then its
 * dangerous grants and the user's changes. Those get their room first: a
 * long manifest is cut, not what warns of it. */
static void package_rights( const char *wap, char *buf, size_t cb, BOOL printed )
{
    static char grants[RIGHTS_MAX];
    package_user_grants( wap, grants, sizeof( grants ), printed );
    package_permissions( wap, buf, cb - strlen( grants ), printed );
    strcat( buf, grants );
}

/* The packages in C:\WARPINE\APPS: their paths into paths (at most max);
 * of two files of one ID the newer version's (ADR-0232). */
static ULONG find_packages( char paths[][CCHMAXPATH], ULONG max )
{
    static struct { char id[65]; char version[32]; } known[MAX_PACKAGES];
    static WRPPACKAGE info = { .cb = sizeof( info ) };
    HDIR         hdir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        n = 1, found = 0;
    if( DosFindFirst( (PCSZ)APPS_DIR "\\*.WAP", &hdir, FILE_NORMAL | FILE_READONLY, &ff, sizeof( ff ), &n, FIL_STANDARD ) )
        return( 0 );
    do {
        char  path[CCHMAXPATH];
        ULONG i = found;
        snprintf( path, sizeof( path ), "%s\\%s", APPS_DIR, ff.achName );
        n = 1;
        if( found == max || found == MAX_PACKAGES ) break;
        /* One that says nothing of itself is listed all the same. */
        if( WrpQueryPackage( (PCSZ)path, &info ) == NO_ERROR ) {
            for( i = 0; i < found && strcmp( known[i].id, info.szId ) != 0; i++ );
            if( i < found && !newer_version( info.szVersion, known[i].version ) ) continue;
        } else {
            info.szId[0] = info.szVersion[0] = '\0';
        }
        strcpy( known[i].id, info.szId );
        strcpy( known[i].version, info.szVersion );
        strcpy( paths[i], path );
        if( i == found ) found++;
    } while( DosFindNext( hdir, &ff, sizeof( ff ), &n ) == NO_ERROR );
    DosFindClose( hdir );
    return( found );
}

/* ---- the input methods (ADR-0215 stage 5) ---- */

/* The file the session reads them from, whatever profile this program
 * was given as its own (PrfReset). */
#define USER_INI "C:\\OS2\\OS2.INI"
#define MAX_METHODS (MAX_PACKAGES + 1)
/* The most a session uses (input/proto.rs, MAX_ENTRIES). */
#define MAX_USED 16
/* As long a list as the profile may hold. */
#define MAX_METHOD_LIST (MAX_METHODS * 80)

/* The input methods there are: the host's, the installed engines, and any
 * the profile names that are not installed. */
static struct { char id[80]; char name[200]; char languages[200]; BOOL installed; } methods[MAX_METHODS];
static ULONG method_count;
/* Those used, in their order, by their index; and which of the keys. */
static ULONG used_methods[MAX_METHODS];
static ULONG used_count, next_key, input_bar;

static const char *const next_keys[IDD_INPUT_NEXTS] = { "CTRL+SHIFT", "CTRL+SHIFT+SPACE", "NONE" };
static const char *const input_bars[IDD_INPUT_BARS] = { "FLOATING", "DOCKED", "HIDDEN" };

/* The number of input method id, added if there is no such one yet;
 * MAX_METHODS when there is no room. */
static ULONG method( const char *id, const char *name, const char *languages, BOOL installed )
{
    ULONG i;
    for( i = 0; i < method_count; i++ ) if( !strcmp( methods[i].id, id ) ) return( i );
    if( i == MAX_METHODS || strlen( id ) >= sizeof( methods[i].id ) ) return( MAX_METHODS );
    snprintf( methods[i].id, sizeof( methods[i].id ), "%s", id );
    snprintf( methods[i].name, sizeof( methods[i].name ), "%s", name );
    snprintf( methods[i].languages, sizeof( methods[i].languages ), "%s", languages );
    methods[i].installed = installed;
    return( method_count++ );
}

static BOOL is_used( ULONG m )
{
    ULONG i;
    for( i = 0; i < used_count; i++ ) if( used_methods[i] == m ) return( TRUE );
    return( FALSE );
}

/* USER_INI open; it is so already where it is the user profile. */
static HINI open_user_ini( HAB hab )
{
    HINI ini = PrfOpenProfile( hab, (PCSZ)USER_INI );
    if( !ini && ERRORIDERROR( WinGetLastError( hab ) ) == PMERR_INI_FILE_IS_SYS_OR_USER ) return( HINI_USERPROFILE );
    return( ini );
}

static void close_user_ini( HINI ini )
{
    if( ini != HINI_USERPROFILE ) PrfCloseProfile( ini );
}

/* What is installed, and what the profile says. */
static void methods_now( HAB hab )
{
    static char paths[MAX_PACKAGES][CCHMAXPATH], list[MAX_METHOD_LIST];
    char  key[32] = "", bar[32] = "", *id;
    ULONG i, n = find_packages( paths, MAX_PACKAGES );
    HINI  ini = open_user_ini( hab );
    method_count = used_count = next_key = input_bar = 0;
    method( WRP_INPUT_HOST, T( HOST_METHOD ), "", TRUE );
    for( i = 0; i < n; i++ ) {
        WRPPACKAGE info = { .cb = sizeof( info ) };
        char languages[200];
        if( WrpQueryEngineLanguages( (PCSZ)paths[i], (PSZ)languages, sizeof( languages ) ) == NO_ERROR
            && WrpQueryPackage( (PCSZ)paths[i], &info ) == NO_ERROR )
            method( (const char *)info.szId, (const char *)info.szName, languages, TRUE );
    }
    list[0] = 0;
    if( ini ) {
        PrfQueryProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_ENGINES, (PCSZ)"", list, sizeof( list ) );
        PrfQueryProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_NEXTKEY, (PCSZ)"", key, sizeof( key ) );
        PrfQueryProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_BAR, (PCSZ)"", bar, sizeof( bar ) );
        close_user_ini( ini );
    }
    for( id = strtok( list, "; " ); id; id = strtok( NULL, "; " ) ) {
        ULONG m = method( id, id, "", FALSE );
        if( m < MAX_METHODS && used_count < MAX_USED && !is_used( m ) ) used_methods[used_count++] = m;
    }
    if( !used_count ) used_methods[used_count++] = 0;
    for( i = 0; i < IDD_INPUT_NEXTS; i++ ) if( !stricmp( key, next_keys[i] ) ) next_key = i;
    for( i = 0; i < IDD_INPUT_BARS; i++ ) if( !stricmp( bar, input_bars[i] ) ) input_bar = i;
}

/* The IDs of those used, ';' between two. */
static void used_list( char *buf, size_t cb )
{
    ULONG  i;
    size_t at = 0;
    buf[0] = 0;
    for( i = 0; i < used_count && at < cb; i++ )
        at += (size_t)snprintf( buf + at, cb - at, "%s%s", i ? ";" : "", methods[used_methods[i]].id );
}

/* The input bar's place is saved only if it was changed here: its own button
 * may have changed it since the page came up. */
static BOOL save_methods( HAB hab, BOOL save_bar )
{
    static char list[MAX_METHOD_LIST];
    HINI ini = open_user_ini( hab );
    BOOL ok;
    if( !ini ) return( FALSE );
    used_list( list, sizeof( list ) );
    ok = PrfWriteProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_ENGINES, (PCSZ)list )
         && PrfWriteProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_NEXTKEY, (PCSZ)next_keys[next_key] )
         && ( !save_bar || PrfWriteProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_BAR, (PCSZ)input_bars[input_bar] ) );
    if( !save_bar ) {
        char  bar[32];
        ULONG i;
        PrfQueryProfileString( ini, (PCSZ)WRP_INPUT_APP, (PCSZ)WRP_INPUT_BAR, (PCSZ)input_bars[0], bar, sizeof( bar ) );
        for( i = 0; i < IDD_INPUT_BARS; i++ ) if( !stricmp( bar, input_bars[i] ) ) input_bar = i;
    }
    close_user_ini( ini );
    return( ok );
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
    char  label[16], fs[16], line[TEXT_MAX + 64];
    for( d = FIRST_DRIVE; d < DRIVES; d++ ) {
        if( !drive_label( d, label, sizeof( label ) ) ) continue;
        drive_fs( d, fs, sizeof( fs ) );
        snprintf( line, sizeof( line ), "%c:   %-12s %s", (char)( 'A' + d ), label[0] ? label : T( NO_LABEL ), fs );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
}

/* `format`, which takes what the host's settings keep C:\CONFIG.SYS from
 * deciding (ADR-0225), into buf: what is saved here waits until they no
 * longer do. FALSE when they decide nothing. */
static BOOL host_decides( int format, char *buf, size_t cb, BOOL printed )
{
    static const struct { ULONG flag; int name; } parts[] = {
        { WRP_HOST_LANGUAGE, T_PART_LANGUAGE }, { WRP_HOST_COUNTRY, T_PART_REGION }, { WRP_HOST_CODEPAGE, T_PART_CODEPAGE }, { WRP_HOST_ASPECTS, T_PART_ASPECTS }
    };
    char  what[5 * TEXT_MAX] = "", before[sizeof( what )];
    ULONG flags = WrpQueryHostLocale();
    ULONG i, n = 0, all = 0;
    for( i = 0; i < 4; i++ ) if( flags & parts[i].flag ) all++;
    if( !all ) return( FALSE );
    for( i = 0; i < 4; i++ ) {
        if( !( flags & parts[i].flag ) ) continue;
        strcpy( before, what );
        if( !n ) strcpy( what, say( printed, parts[i].name ) );
        else snprintf( what, sizeof( what ), say( printed, n + 1 == all ? T_HOST_AND : T_HOST_COMMA ), before, say( printed, parts[i].name ) );
        n++;
    }
    snprintf( buf, cb, say( printed, format ), what );
    return( TRUE );
}

/* The lists' orders: the tables' rows by their names in the user's
 * language. */
static int in_order( const void *a, const void *b, BOOL of_regions )
{
    int   i = *(const int *)a, j = *(const int *)b;
    ULONG way = WinCompareStrings( 0, 0, 0, (PCSZ)shown_name( of_regions ? regions[i].name : languages[i].name ),
                                   (PCSZ)shown_name( of_regions ? regions[j].name : languages[j].name ), 0 );
    return( way == WCS_LT ? -1 : way == WCS_GT ? 1 : i - j );
}
static int regions_in_order( const void *a, const void *b ) { return( in_order( a, b, TRUE ) ); }
static int languages_in_order( const void *a, const void *b ) { return( in_order( a, b, FALSE ) ); }

static const int *order( BOOL of_regions )
{
    static int  rows[2][N_REGIONS > N_LANGUAGES ? N_REGIONS : N_LANGUAGES];
    static BOOL sorted[2];
    int i, n = of_regions ? N_REGIONS : N_LANGUAGES;
    of_regions = !!of_regions;
    if( !sorted[of_regions] ) {
        for( i = 0; i < n; i++ ) rows[of_regions][i] = i;
        qsort( rows[of_regions], n, sizeof( int ), of_regions ? regions_in_order : languages_in_order );
        sorted[of_regions] = TRUE;
    }
    return( rows[of_regions] );
}

/* A drop-down list of `none`, then of the languages or the regions, and of
 * `now` when it is neither ("" for none): a locale nobody listed is kept. */
static void fill_locales( HWND list, BOOL of_regions, const char *none, const char *now )
{
    ULONG i, n = of_regions ? N_REGIONS : N_LANGUAGES, at = 0;
    const int *rows = order( of_regions );
    WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( none ) );
    for( i = 0; i < n; i++ ) {
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), 
                    MPFROMP( shown_name( of_regions ? regions[rows[i]].name : languages[rows[i]].name ) ) );
        if( now[0] && !strcmp( of_regions ? regions[rows[i]].locale : languages[rows[i]].locale, now ) ) at = i + 1;
    }
    if( now[0] && !at ) {
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( now ) );
        at = n + 1;
    }
    WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( (SHORT)at ), MPFROMSHORT( TRUE ) );
}

/* The locale selected in such a list into `now`, which stays for the one
 * nobody listed. */
static void selected_locale( HWND list, BOOL of_regions, char *now )
{
    LONG i = (SHORT)SHORT1FROMMR( WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    const int *rows = order( of_regions );
    if( i <= 0 ) now[0] = 0;
    else if( (ULONG)i <= ( of_regions ? N_REGIONS : N_LANGUAGES ) ) strcpy( now, of_regions ? regions[rows[i - 1]].locale : languages[rows[i - 1]].locale );
}

/* An amount or a number, `whole` thousands and `rest`, with `decimals`. */
static void format_number( char *out, size_t cb, const COUNTRYINFO *ci, int decimals )
{
    if( decimals ) snprintf( out, cb, "1%s234%s%0*d", (const char *)ci->szThousandsSeparator, (const char *)ci->szDecimal, decimals, 56 );
    else snprintf( out, cb, "1%s234", (const char *)ci->szThousandsSeparator );
}

/* The page's line: today, now, a number and an amount as the choice has
 * them, before it is saved. */
static void show_preview( HWND page )
{
    COUNTRYINFO ci;
    DATETIME    t;
    char        text[WRP_LOCALE_MAX], line[TEXT_MAX + 160], date[32], hour[24], number[32], money[48];
    const char *sep;
    locale_text( &chosen, text, sizeof( text ) );
    line[0] = 0;
    if( WrpQueryLocaleInfo( (PCSZ)text, 0, &ci, sizeof( ci ) ) == NO_ERROR && DosGetDateTime( &t ) == NO_ERROR ) {
        int m = t.month, d = t.day, h = t.hours;
        sep = (const char *)ci.szDateSeparator;
        if( ci.fsDateFmt == 2 ) snprintf( date, sizeof( date ), "%04d%s%02d%s%02d", t.year, sep, m, sep, d );
        else snprintf( date, sizeof( date ), "%02d%s%02d%s%04d", ci.fsDateFmt == 1 ? d : m, sep, ci.fsDateFmt == 1 ? m : d, sep, t.year );
        sep = (const char *)ci.szTimeSeparator;
        if( ci.fsTimeFmt & 1 ) snprintf( hour, sizeof( hour ), "%02d%s%02d", h, sep, t.minutes );
        else snprintf( hour, sizeof( hour ), "%d%s%02d %s", h % 12 ? h % 12 : 12, sep, t.minutes, h < 12 ? "AM" : "PM" );
        format_number( number, sizeof( number ), &ci, ci.cDecimalPlace );
        sep = ci.fsCurrencyFmt & 2 ? " " : "";
        if( ci.fsCurrencyFmt & 1 ) snprintf( money, sizeof( money ), "%s%s%s", number, sep, (const char *)ci.szCurrency );
        else snprintf( money, sizeof( money ), "%s%s%s", (const char *)ci.szCurrency, sep, number );
        format_number( number, sizeof( number ), &ci, 2 );
        snprintf( line, sizeof( line ), T( PREVIEW ), date, hour, number, money );
    }
    set_text( page, IDD_LOCALE_PREVIEW, line );
}

static void fill_locale( HWND page )
{
    char  text[6 * TEXT_MAX];
    ULONG i;
    read_locales( &chosen );
    fill_locales( WinWindowFromID( page, IDD_LANGUAGE ), FALSE, T( NOT_SET ), chosen.language );
    for( i = 0; i < NEXT_LANGUAGES; i++ ) fill_locales( WinWindowFromID( page, IDD_LANGUAGE_NEXT + i ), FALSE, T( NONE ), chosen.next[i] );
    snprintf( text, sizeof( text ), T( COUNTRY_NUMBER ), (unsigned long)chosen.country );
    fill_locales( WinWindowFromID( page, IDD_REGION ), TRUE, T( NOT_SET ), chosen.region ? chosen.region->locale : chosen.country ? text : "" );
    snprintf( text, sizeof( text ), "%lu", (unsigned long)chosen.codepage );
    set_text( page, IDD_CODEPAGE, chosen.codepage ? text : "" );
    show_preview( page );
    if( host_decides( T_HOST_DECIDES, text, sizeof( text ), FALSE ) ) {
        set_text( page, IDD_LOCALE_STATUS, text );
        host_decides( T_HOST_DECIDES, text, sizeof( text ), TRUE );
        printf( "config: %s\n", text );
    }
}

/* The user picked another language or region. */
static void locale_selected( HWND page, ULONG id )
{
    HWND list = WinWindowFromID( page, id );
    if( id == IDD_LANGUAGE ) {
        char before[LOCALE_MAX];
        strcpy( before, chosen.language );
        selected_locale( list, FALSE, chosen.language );
        /* Another language's texts need another code page: its own. */
        if( strcmp( before, chosen.language ) ) set_text( page, IDD_CODEPAGE, "" );
    } else if( id >= IDD_LANGUAGE_NEXT && id < IDD_LANGUAGE_NEXT + NEXT_LANGUAGES ) {
        selected_locale( list, FALSE, chosen.next[id - IDD_LANGUAGE_NEXT] );
    } else {
        LONG i = (SHORT)SHORT1FROMMR( WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
        if( i >= 0 && (ULONG)i <= N_REGIONS ) {
            chosen.region = i ? &regions[order( TRUE )[i - 1]] : NULL;
            chosen.country = i ? chosen.region->country : 0;
        }
    }
    show_preview( page );
}

static MRESULT EXPENTRY AspectsProc( HWND dlg, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    ULONG a;
    switch( msg ) {
    case WM_INITDLG:
        for( a = 0; a < ASPECTS; a++ )
            fill_locales( WinWindowFromID( dlg, IDD_ASPECT_FIRST + a ), a < REGIONAL_ASPECTS, a < REGIONAL_ASPECTS ? T( REGIONS ) : T( LANGUAGES ),
                          chosen.aspect[a] );
        return( (MRESULT)FALSE );
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == DID_OK )
            for( a = 0; a < ASPECTS; a++ ) selected_locale( WinWindowFromID( dlg, IDD_ASPECT_FIRST + a ), a < REGIONAL_ASPECTS, chosen.aspect[a] );
        WinDismissDlg( dlg, SHORT1FROMMP( mp1 ) );
        return( 0 );
    }
    return( WinDefDlgProc( dlg, msg, mp1, mp2 ) );
}

static void save_locale_page( HWND page )
{
    char    text[WRP_LOCALE_MAX], line[6 * TEXT_MAX], typed[32];
    BOOL    ok = TRUE;
    ULONG   codepage = 0;
    APIRET  rc;
    WinQueryWindowText( WinWindowFromID( page, IDD_CODEPAGE ), sizeof( typed ), (PCH)typed );
    if( typed[0] ) {
        codepage = number_of( page, IDD_CODEPAGE, 10, &ok );
        if( !codepage || codepage > 65535 ) ok = FALSE;
    }
    if( !ok ) {
        set_text( page, IDD_LOCALE_STATUS, T( NO_CODEPAGE ) );
        return;
    }
    /* The old first one goes behind the new (CODEPAGE=ppp,sss). */
    if( codepage && codepage != chosen.codepage && chosen.codepage ) chosen.second = chosen.codepage;
    if( codepage && codepage == chosen.second ) chosen.second = 0;
    chosen.codepage = codepage;
    tidy_next( &chosen );
    locale_text( &chosen, text, sizeof( text ) );
    if( ( rc = save_locales( &chosen ) ) != NO_ERROR ) {
        snprintf( line, sizeof( line ), T( CONFIG_NOT_WRITTEN ), (unsigned long)rc );
        printf( "config: locale not saved (%lu)\n", (unsigned long)rc );
    } else {
        /* The running programs take the formats now; the language and the
         * code page are for those started afterwards. */
        rc = WrpSetSessionLocale( (PCSZ)text );
        if( !host_decides( T_SAVED_HOST_DECIDES, line, sizeof( line ), FALSE ) )
            snprintf( line, sizeof( line ), "%s", rc != NO_ERROR ? T( SAVED_LATER ) : T( SAVED ) );
        printf( "config: saved locale %s codepage %lu (%lu)\n", text, (unsigned long)codepage, (unsigned long)rc );
    }
    set_text( page, IDD_LOCALE_STATUS, line );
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
    f->pTitleData = (PVOID)T( LAYOUT );
    f->offStruct = FIELDOFFSET( LAYOUTRECORD, name );
    f->cxWidth = LAYOUT_NAME_WIDTH;
    f = f->pNextFieldInfo;
    f->flData = CFA_STRING | CFA_FIREADONLY;
    f->flTitle = CFA_LEFT | CFA_FITITLEREADONLY;
    f->pTitleData = (PVOID)T( LAYOUT_COUNTRY );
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
        r->country = (PSZ)shown_name( layouts[i].country );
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
    char  text[2 * TEXT_MAX];
    for( i = 0; i < IDD_COLOR_ROWS; i++ ) {
        snprintf( text, sizeof( text ), T( LABEL ), app_text( colors[i].name ) );
        set_text( page, IDD_COLOR_LABEL + i, text );
        snprintf( text, sizeof( text ), "%06lX", (unsigned long)( WinQuerySysColor( HWND_DESKTOP, colors[i].index, 0 ) & 0xFFFFFF ) );
        set_text( page, IDD_COLOR_FIRST + i, text );
    }
}

static void fill_screen( HWND page )
{
    char text[2 * TEXT_MAX];
    snprintf( text, sizeof( text ), T( SCREEN_SIZE ),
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
        WRPPACKAGE info = { .cb = sizeof( info ) };
        char line[CCHMAXPATH + 2 * TEXT_MAX];
        if( WrpQueryPackage( (PCSZ)package_paths[i], &info ) == NO_ERROR )
            snprintf( line, sizeof( line ), "%s (%s %s)", info.szName, info.szId, info.szVersion );
        else
            snprintf( line, sizeof( line ), T( NOT_A_PACKAGE ), strrchr( package_paths[i], '\\' ) + 1 );
        WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( LIT_END ), MPFROMP( line ) );
    }
    if( !package_count ) WinSetWindowText( WinWindowFromID( page, IDD_PACKAGE_PERMS ), (PCSZ)T( NO_PACKAGES ) );
    else WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( 0 ), MPFROMSHORT( TRUE ) );
}

/* The method selected on the Input page: in the list last chosen from. */
static ULONG selected_method = MAX_METHODS;

/* Tell of the selected one below the lists. */
static void about_method( HWND page )
{
    char text[400 + TEXT_MAX] = "";
    if( selected_method < method_count ) {
        if( !methods[selected_method].installed ) snprintf( text, sizeof( text ), T( METHOD_MISSING ), methods[selected_method].id );
        else if( methods[selected_method].languages[0] )
            snprintf( text, sizeof( text ), T( METHOD_TYPES ), methods[selected_method].name, methods[selected_method].languages );
        else snprintf( text, sizeof( text ), "%s", methods[selected_method].name );
    }
    set_text( page, IDD_INPUT_ABOUT, text );
    WinEnableWindow( WinWindowFromID( page, IDD_INPUT_CLEAR ), selected_method && selected_method < method_count );
}

/* Both lists as the methods are, the selected one selected again. Those used
 * stand in the user's order, the others by their names. */
static void show_methods( HWND page )
{
    HWND  used = WinWindowFromID( page, IDD_INPUT_USED ), others = WinWindowFromID( page, IDD_INPUT_OTHERS );
    ULONG i, selected = selected_method;
    WinSendMsg( used, LM_DELETEALL, 0, 0 );
    WinSendMsg( others, LM_DELETEALL, 0, 0 );
    for( i = 0; i < used_count + method_count; i++ ) {
        ULONG m = i < used_count ? used_methods[i] : i - used_count;
        HWND  list = i < used_count ? used : others;
        SHORT at;
        if( i >= used_count && ( is_used( m ) || !methods[m].installed ) ) continue;
        at = SHORT1FROMMR( WinSendMsg( list, LM_INSERTITEM, MPFROMSHORT( list == used ? LIT_END : LIT_SORTASCENDING ),
                                       MPFROMP( methods[m].name ) ) );
        WinSendMsg( list, LM_SETITEMHANDLE, MPFROMSHORT( at ), MPFROMLONG( m ) );
        if( m == selected ) WinSendMsg( list, LM_SELECTITEM, MPFROMSHORT( at ), MPFROMSHORT( TRUE ) );
    }
    selected_method = selected;
    about_method( page );
}

static void fill_input( HWND page )
{
    methods_now( WinQueryAnchorBlock( page ) );
    selected_method = used_methods[0];
    show_methods( page );
    WinSendDlgItemMsg( page, IDD_INPUT_NEXT + next_key, BM_SETCHECK, MPFROMSHORT( 1 ), 0 );
    WinSendDlgItemMsg( page, IDD_INPUT_BAR + input_bar, BM_SETCHECK, MPFROMSHORT( 1 ), 0 );
    if( WrpQueryHostLocale() & WRP_HOST_ENGINE ) {
        set_text( page, IDD_INPUT_STATUS, T( HOST_NAMES_ENGINE ) );
        printf( "config: the host names the engine\n" );
    }
}

/* A selection in list id: the other list has none then. */
static void method_selected( HWND page, ULONG id )
{
    HWND  list = WinWindowFromID( page, id );
    SHORT at = SHORT1FROMMR( WinSendMsg( list, LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
    if( at < 0 ) return;
    selected_method = (ULONG)LONGFROMMR( WinSendMsg( list, LM_QUERYITEMHANDLE, MPFROMSHORT( at ), 0 ) );
    WinSendDlgItemMsg( page, id == IDD_INPUT_USED ? IDD_INPUT_OTHERS : IDD_INPUT_USED, LM_SELECTITEM,
                       MPFROMSHORT( LIT_NONE ), 0 );
    about_method( page );
}

/* Add, Remove, Up or Down for the selected method. */
static void change_methods( HWND page, ULONG command )
{
    ULONG at;
    if( selected_method >= method_count ) return;
    for( at = 0; at < used_count && used_methods[at] != selected_method; at++ ) {}
    if( command == IDD_INPUT_ADD ) {
        if( at == used_count ) {
            if( used_count == MAX_USED ) { set_text( page, IDD_INPUT_STATUS, T( TOO_MANY_METHODS ) ); return; }
            used_methods[used_count++] = selected_method;
        }
    } else if( at == used_count ) {
        return;
    } else if( command == IDD_INPUT_REMOVE ) {
        if( used_count == 1 ) { set_text( page, IDD_INPUT_STATUS, T( ONE_METHOD ) ); return; }
        for( used_count--; at < used_count; at++ ) used_methods[at] = used_methods[at + 1];
    } else {
        ULONG to = command == IDD_INPUT_UP ? at - 1 : at + 1;
        if( to >= used_count ) return;
        used_methods[at] = used_methods[to];
        used_methods[to] = selected_method;
    }
    set_text( page, IDD_INPUT_STATUS, "" );
    show_methods( page );
}

static void save_input( HWND page )
{
    static char list[MAX_METHOD_LIST];
    ULONG  i, shown = input_bar;
    APIRET rc;
    for( i = 0; i < IDD_INPUT_NEXTS; i++ )
        if( LONGFROMMR( WinSendDlgItemMsg( page, IDD_INPUT_NEXT + i, BM_QUERYCHECK, 0, 0 ) ) ) next_key = i;
    for( i = 0; i < IDD_INPUT_BARS; i++ )
        if( LONGFROMMR( WinSendDlgItemMsg( page, IDD_INPUT_BAR + i, BM_QUERYCHECK, 0, 0 ) ) ) input_bar = i;
    if( !save_methods( WinQueryAnchorBlock( page ), input_bar != shown ) ) {
        set_text( page, IDD_INPUT_STATUS, T( NOT_SAVED ) );
        printf( "config: input methods not saved\n" );
        return;
    }
    WinSendDlgItemMsg( page, IDD_INPUT_BAR + input_bar, BM_CLICK, 0, 0 );
    used_list( list, sizeof( list ) );
    printf( "config: saved input methods %s next %s bar %s\n", list, next_keys[next_key], input_bars[input_bar] );
    rc = WrpApplyInputMethods();
    printf( "config: input methods applied %lu\n", (unsigned long)rc );
    set_text( page, IDD_INPUT_STATUS, WrpQueryHostLocale() & WRP_HOST_ENGINE ? T( SAVED_HOST_NAMES )
              : rc ? T( SAVED_NEXT ) : T( SAVED_NOW ) );
}

static void clear_learned( HWND page )
{
    char   text[200 + TEXT_MAX];
    APIRET rc;
    if( !selected_method || selected_method >= method_count ) return;
    snprintf( text, sizeof( text ), T( CLEAR ), methods[selected_method].name );
    if( WinMessageBox( HWND_DESKTOP, page, (PCSZ)text, (PCSZ)T( APP_TITLE ), 0, MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_MOVEABLE )
        != MBID_YES ) return;
    rc = WrpClearEngineData( (PCSZ)methods[selected_method].id );
    if( rc ) snprintf( text, sizeof( text ), T( NOT_CLEARED ), (unsigned long)rc );
    else snprintf( text, sizeof( text ), "%s", T( CLEARED ) );
    set_text( page, IDD_INPUT_STATUS, text );
    printf( "config: cleared %s %lu\n", methods[selected_method].id, (unsigned long)rc );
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
            char text[2 * TEXT_MAX];
            snprintf( text, sizeof( text ), T( NO_COLOR ), app_text( colors[i].name ) );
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
        case ID_PAGE_LOCALE:   fill_locale( page ); break;
        case ID_PAGE_COLORS:   fill_colors( page ); break;
        case ID_PAGE_SCREEN:   fill_screen( page ); break;
        case ID_PAGE_PACKAGES: fill_packages( page ); break;
        case ID_PAGE_KEYBOARD: fill_keyboard( page ); break;
        case ID_PAGE_POINTER:  fill_pointer( page ); break;
        case ID_PAGE_INPUT:    fill_input( page ); break;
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
        if( ( SHORT1FROMMP( mp1 ) == IDD_INPUT_USED || SHORT1FROMMP( mp1 ) == IDD_INPUT_OTHERS ) && SHORT2FROMMP( mp1 ) == LN_SELECT )
            method_selected( page, SHORT1FROMMP( mp1 ) );
        if( ( SHORT1FROMMP( mp1 ) == IDD_LANGUAGE || SHORT1FROMMP( mp1 ) == IDD_REGION
              || ( SHORT1FROMMP( mp1 ) >= IDD_LANGUAGE_NEXT && SHORT1FROMMP( mp1 ) < IDD_LANGUAGE_NEXT + NEXT_LANGUAGES ) ) && SHORT2FROMMP( mp1 ) == CBN_LBSELECT )
            locale_selected( page, SHORT1FROMMP( mp1 ) );
        /* Enter or a double click takes one into use, or out of it. */
        if( SHORT2FROMMP( mp1 ) == LN_ENTER && SHORT1FROMMP( mp1 ) == IDD_INPUT_USED ) change_methods( page, IDD_INPUT_REMOVE );
        if( SHORT2FROMMP( mp1 ) == LN_ENTER && SHORT1FROMMP( mp1 ) == IDD_INPUT_OTHERS ) change_methods( page, IDD_INPUT_ADD );
        if( SHORT1FROMMP( mp1 ) == IDD_PACKAGE_LIST && SHORT2FROMMP( mp1 ) == LN_SELECT ) {
            SHORT i = SHORT1FROMMR( WinSendMsg( HWNDFROMMP( mp2 ), LM_QUERYSELECTION, MPFROMSHORT( LIT_FIRST ), 0 ) );
            static char perms[2 * RIGHTS_MAX];
            if( i >= 0 && (ULONG)i < package_count ) {
                package_rights( package_paths[i], perms, sizeof( perms ), FALSE );
                set_text( page, IDD_PACKAGE_PERMS, perms );
            }
        }
        return( 0 );
    case WM_COMMAND:
        switch( SHORT1FROMMP( mp1 ) ) {
        case IDD_LOCALE_SAVE:
            save_locale_page( page );
            return( 0 );
        case IDD_ASPECTS:
            if( WinDlgBox( HWND_DESKTOP, page, AspectsProc, NULLHANDLE, ID_ASPECTS, NULL ) == DID_OK ) show_preview( page );
            return( 0 );
        case IDD_KEYBOARD_SAVE: {
            char   typed[32], name[LAYOUT_NAME_MAX], text[2 * TEXT_MAX];
            APIRET rc;
            WinQueryWindowText( WinWindowFromID( page, IDD_KEYBOARD ), sizeof( typed ), (PCH)typed );
            if( !known_layout( typed, name, sizeof( name ) ) ) {
                set_text( page, IDD_KEYBOARD_STATUS, T( NO_LAYOUT ) );
                printf( "config: keyboard not saved (no such layout)\n" );
            } else if( ( rc = save_keyboard( name ) ) != NO_ERROR ) {
                snprintf( text, sizeof( text ), T( CONFIG_NOT_WRITTEN ), (unsigned long)rc );
                set_text( page, IDD_KEYBOARD_STATUS, text );
                printf( "config: keyboard not saved (%lu)\n", (unsigned long)rc );
            } else {
                snprintf( text, sizeof( text ), T( LAYOUT_SAVED ), name );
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
            char  text[2 * TEXT_MAX];
            if( !ok || ms < WRP_DBLCLK_MIN || ms > WRP_DBLCLK_MAX ) {
                set_text( page, IDD_POINTER_STATUS, T( NO_TIME ) );
                printf( "config: pointer not saved (the double-click time)\n" );
            } else if( !wrp_save_pointer( swap, (LONG)ms ) ) {
                set_text( page, IDD_POINTER_STATUS, T( NOT_SAVED ) );
                printf( "config: pointer not saved\n" );
            } else {
                snprintf( text, sizeof( text ), swap ? T( POINTER_SAVED_SWAPPED ) : T( POINTER_SAVED ), (unsigned long)ms );
                set_text( page, IDD_POINTER_STATUS, text );
                printf( "config: saved pointer swap %d double-click %lu\n", swap ? 1 : 0, (unsigned long)ms );
            }
            return( 0 );
        }
        case IDD_INPUT_ADD: case IDD_INPUT_REMOVE: case IDD_INPUT_UP: case IDD_INPUT_DOWN:
            change_methods( page, SHORT1FROMMP( mp1 ) );
            return( 0 );
        case IDD_INPUT_SAVE:
            save_input( page );
            return( 0 );
        case IDD_INPUT_CLEAR:
            clear_learned( page );
            return( 0 );
        case IDD_COLOR_APPLY:
            if( apply_colors( page ) ) set_text( page, IDD_COLOR_STATUS, T( COLORS_APPLIED ) );
            return( 0 );
        case IDD_COLOR_SAVE:
            if( !apply_colors( page ) ) return( 0 );
            if( wrp_save_colors() ) {
                set_text( page, IDD_COLOR_STATUS, T( COLORS_SAVED ) );
                printf( "config: colours saved\n" );
            } else {
                set_text( page, IDD_COLOR_STATUS, T( COLORS_NOT_SAVED ) );
            }
            return( 0 );
        case IDD_COLOR_RESET:
            WinSetSysColors( HWND_DESKTOP, LCOL_RESET, LCOLF_INDRGB, 0, 0, NULL );
            wrp_forget_colors();
            fill_colors( page );
            set_text( page, IDD_COLOR_STATUS, T( COLORS_RESET ) );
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

static void list_facts( HAB hab )
{
    ULONG d, country, codepage, i;
    char  label[16], fs[16];
    static char perms[2 * RIGHTS_MAX];
    for( d = FIRST_DRIVE; d < DRIVES; d++ )
        if( drive_label( d, label, sizeof( label ) ) ) {
            drive_fs( d, fs, sizeof( fs ) );
            printf( "config: drive %c: %s (%s)\n", (char)( 'A' + d ), label, fs );
        }
    country_now( &country, &codepage );
    printf( "config: country %lu codepage %lu\n", (unsigned long)country, (unsigned long)codepage );
    for( i = WRP_LC_MESSAGES; i <= WRP_LC_NUMERIC; i++ ) {
        char name[LOCALE_MAX];
        if( WrpQueryLocale( i, (PSZ)name, sizeof( name ) ) == NO_ERROR ) printf( i == WRP_LC_MESSAGES ? "config: locales %s" : " %s", name );
    }
    printf( "\n" );
    if( WrpQueryLanguages( NULL, (PSZ)perms, sizeof( perms ) ) == NO_ERROR ) printf( "config: languages %s\n", perms );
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
    methods_now( hab );
    used_list( perms, sizeof( perms ) );
    printf( "config: input methods %s next %s bar %s\n", perms, next_keys[next_key], input_bars[input_bar] );
    for( i = 1; i < method_count; i++ )
        printf( "config: input engine %s (%s) %s\n", methods[i].id, methods[i].languages, methods[i].installed ? "installed" : "not installed" );
    package_count = find_packages( package_paths, MAX_PACKAGES );
    for( i = 0; i < package_count; i++ ) {
        WRPPACKAGE info = { .cb = sizeof( info ) };
        char *line;
        if( WrpQueryPackage( (PCSZ)package_paths[i], &info ) ) continue;
        printf( "config: package %s\n", info.szId );
        package_rights( package_paths[i], perms, sizeof( perms ), TRUE );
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
            if( !stricmp( argv[a], "COUNTRY" ) ) first = 1;     /* its name before ADR-0233 */
        }
    }
    if( list ) {
        list_facts( hab );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return( 0 );
    }
    WinRegisterClass( hab, CLIENT_CLASS, ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, CLIENT_CLASS, T( APP_TITLE ), 0, NULLHANDLE, ID_CONFIG, &client );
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
        WinSendMsg( notebook, BKM_SETTABTEXT, MPFROMLONG( page_ids[i] ), MPFROMP( app_text( pages[i].tab ) ) );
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
