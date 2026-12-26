/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * locale_test - a language and a region apart (ADR-0233): a reader of
 * Taiwanese Mandarin who lives in Japan. The texts are in the one, the
 * dates and the yen are the other's.
 *
 * Run it as `warpine --language zh_TW --country JP --codepage 1208`; the
 * checks are for that. It reads LANG and LC_... in its environment, asks
 * WrpQueryLocale, WrpQueryLocaleInfo and DosQueryCtryInfo, and changes the
 * session's locale (WrpSetSessionLocale). The source is UTF-8.
 *
 * Each check is written to stdout:
 *
 *   locale_test: <name>: ok
 *   locale_test: <name>: FAIL
 *
 * followed by "locale_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_DOSNLS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define LC_MESSAGES_NOW  0      /* WRP_LC_* of Warpine's os2/warpine.h */
#define LC_TIME_NOW      3
#define LC_MONETARY_NOW  4

typedef APIRET (APIENTRY *SETLOCALE)( PCSZ );
typedef APIRET (APIENTRY *QUERYLOCALE)( ULONG, PSZ, ULONG );
typedef APIRET (APIENTRY *QUERYINFO)( PCSZ, ULONG, PCOUNTRYINFO, ULONG );

static SETLOCALE   set_locale;
static QUERYLOCALE query_locale;
static QUERYINFO   query_info;
static int         n_checks = 0, n_passed = 0;

/* The program's texts, by language. */
static const struct { const char *lang, *text; } messages[] = {
    { "zh_TW", "今天是 %s，餘額 %s。" },
    { "ja",    "本日は%s、残高は%sです。" },
    { "",      "Today is %s, the balance is %s." }
};

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, int ok )
{
    char line[160];
    sprintf( line, "locale_test: %s: %s\r\n", what, ok ? "ok" : "FAIL" );
    write_stdout( line );
    n_checks++;
    if( ok ) n_passed++;
}

static int is_locale( ULONG category, const char *want )
{
    char name[32];
    return query_locale( category, (PSZ)name, sizeof( name ) ) == NO_ERROR && !strcmp( name, want );
}

/* Whether the environment has `name` as `want` (NULL: not at all). */
static int env_is( const char *name, const char *want )
{
    PSZ value = NULL;
    if( DosScanEnv( (PSZ)name, (PVOID)&value ) != NO_ERROR ) return want == NULL;
    return want != NULL && !strcmp( (const char *)value, want );
}

static int info_now( COUNTRYINFO *ci )
{
    COUNTRYCODE cc;
    ULONG       got = 0;
    memset( &cc, 0, sizeof( cc ) );
    memset( ci, 0, sizeof( *ci ) );
    return DosQueryCtryInfo( sizeof( *ci ), &cc, ci, &got ) == NO_ERROR;
}

static void format_date( char *out, const COUNTRYINFO *ci, int y, int m, int d )
{
    const char *sep = (const char *)ci->szDateSeparator;
    if( ci->fsDateFmt == 2 )      sprintf( out, "%04d%s%02d%s%02d", y, sep, m, sep, d );
    else if( ci->fsDateFmt == 1 ) sprintf( out, "%02d%s%02d%s%04d", d, sep, m, sep, y );
    else                          sprintf( out, "%02d%s%02d%s%04d", m, sep, d, sep, y );
}

/* `whole` thousands and `rest` of a currency, without decimals. */
static void format_money( char *out, const COUNTRYINFO *ci, int whole, int rest )
{
    char number[32];
    int  after = ci->fsCurrencyFmt & 1, spaced = ci->fsCurrencyFmt & 2;
    sprintf( number, "%d%s%03d", whole, (const char *)ci->szThousandsSeparator, rest );
    if( after ) sprintf( out, "%s%s%s", number, spaced ? " " : "", (const char *)ci->szCurrency );
    else        sprintf( out, "%s%s%s", (const char *)ci->szCurrency, spaced ? " " : "", number );
}

/* The program's line, in the language of LC_MESSAGES now. */
static void say( char *out, const COUNTRYINFO *ci )
{
    char lang[32], date[32], money[32];
    int  i = 0;
    if( query_locale( LC_MESSAGES_NOW, (PSZ)lang, sizeof( lang ) ) != NO_ERROR ) lang[0] = 0;
    while( strncmp( lang, messages[i].lang, strlen( messages[i].lang ) ) != 0 ) i++;
    format_date( date, ci, 2026, 12, 26 );
    format_money( money, ci, 98, 765 );
    sprintf( out, messages[i].text, date, money );
}

static int calls_found( void )
{
    HMODULE hmod;
    char    fail[CCHMAXPATH];
    return DosLoadModule( (PSZ)fail, sizeof( fail ), (PSZ)"WARPINE", &hmod ) == NO_ERROR
        && DosQueryProcAddr( hmod, 0, (PSZ)"WrpSetSessionLocale", (PFN *)&set_locale ) == NO_ERROR
        && DosQueryProcAddr( hmod, 0, (PSZ)"WrpQueryLocale", (PFN *)&query_locale ) == NO_ERROR
        && DosQueryProcAddr( hmod, 0, (PSZ)"WrpQueryLocaleInfo", (PFN *)&query_info ) == NO_ERROR;
}

int main( void )
{
    COUNTRYINFO ci, other;
    char        line[200], small[5];
    ULONG       cps[3], got = 0;

    check( "WARPINE has the three calls", calls_found() );
    if( n_passed == 0 ) return 1;

    check( "LANG is the language", env_is( "LANG", "zh_TW" ) );
    check( "LC_TIME, LC_MONETARY and LC_NUMERIC are the region's",
           env_is( "LC_TIME", "ja_JP" ) && env_is( "LC_MONETARY", "ja_JP" ) && env_is( "LC_NUMERIC", "ja_JP" ) );
    check( "LC_COLLATE is not set, being LANG's", env_is( "LC_COLLATE", NULL ) );
    check( "WrpQueryLocale agrees", is_locale( LC_MESSAGES_NOW, "zh_TW" ) && is_locale( LC_TIME_NOW, "ja_JP" ) );

    check( "DosQueryCtryInfo gives Japan's formats",
           info_now( &ci ) && ci.country == 81 && ci.fsDateFmt == 2 && ci.cDecimalPlace == 0 );
    say( line, &ci );
    write_stdout( line );
    write_stdout( "\r\n" );
    check( "Mandarin with Japan's date and yen", !strcmp( line, "今天是 2026/12/26，餘額 ¥98,765。" ) );

    /* What another choice would look like. */
    check( "WrpQueryLocaleInfo(COUNTRY=DE)",
           query_info( (PCSZ)"COUNTRY=DE", 1252, &other, sizeof( other ) ) == NO_ERROR && other.country == 49 && other.codepage == 1252 );
    check( "  gives Germany's date and euro in that code page",
           other.fsDateFmt == 1 && other.szDateSeparator[0] == '.' && (UCHAR)other.szCurrency[0] == 0x80 && other.szDecimal[0] == ',' );
    check( "  and changes nothing",
           query_info( NULL, 0, &other, sizeof( other ) ) == NO_ERROR && !memcmp( &other, &ci, sizeof( ci ) ) );
    check( "  a wrong size is refused", query_info( NULL, 0, &other, sizeof( other ) - 1 ) == ERROR_INVALID_PARAMETER );
    check( "  an unknown code page is refused", query_info( NULL, 1, &other, sizeof( other ) ) == ERROR_INVALID_CODE_PAGE );
    check( "WrpQueryLocale: no such category", query_locale( 6, (PSZ)line, sizeof( line ) ) == ERROR_INVALID_PARAMETER );
    check( "WrpQueryLocale: a buffer too small", query_locale( LC_TIME_NOW, (PSZ)small, sizeof( small ) ) == ERROR_BUFFER_OVERFLOW );

    /* The session changes while the program runs. */
    check( "WrpSetSessionLocale refuses a locale nobody knows",
           set_locale( (PCSZ)"COUNTRY=DE;LANG=xx_YY" ) == ERROR_INVALID_PARAMETER );
    check( "  and takes no half of it", info_now( &other ) && other.country == 81 );
    check( "WrpSetSessionLocale takes all at once",
           set_locale( (PCSZ)"COUNTRY=DE;LANG=ja_JP;LC_MONETARY=ja_JP" ) == NO_ERROR );
    info_now( &ci );
    say( line, &ci );
    write_stdout( line );
    write_stdout( "\r\n" );
    check( "  the language of new texts is the session's", is_locale( LC_MESSAGES_NOW, "ja_JP" ) );
    check( "  Japanese with Germany's date and yen", ci.country == 49 && !strcmp( line, "本日は26.12.2026、残高は¥98.765です。" ) );
    check( "  the environment stays as it started", env_is( "LANG", "zh_TW" ) && env_is( "LC_TIME", "ja_JP" ) );
    check( "  and so does the code page",
           DosQueryCp( sizeof( cps ), cps, &got ) == NO_ERROR && cps[0] == 1208 );

    sprintf( line, "locale_test: done %d/%d\r\n", n_passed, n_checks );
    write_stdout( line );
    return n_passed == n_checks ? 0 : 1;
}
