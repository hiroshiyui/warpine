/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * uni_test - LIBUNI.DLL's locales, characters and strings (ADR-0234), for
 * the reader of Taiwanese Mandarin who lives in Japan (ADR-0233): the
 * empty locale name gives this program that user's six locales.
 *
 * Run it as `warpine --language zh_TW --country JP`; the checks are for
 * that. What it shows is UTF-8, converted by UCONV. The source is UTF-8.
 *
 * Each check is written to stdout:
 *
 *   uni_test: <name>: ok
 *   uni_test: <name>: FAIL
 *
 * followed by "uni_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <unidef.h>
#include <uconv.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define NO_OBJECT ((void *)1)
#define BUFFERS   64      /* more texts than a function has at once */

static int         n_checks = 0, n_passed = 0;
static UconvObject utf8;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, int ok )
{
    char line[160];
    sprintf( line, "uni_test: %s: %s\r\n", what, ok ? "ok" : "FAIL" );
    write_stdout( line );
    n_checks++;
    if( ok ) n_passed++;
}

/* A UTF-8 text as UniChars, in one of many buffers used in turn. */
static UniChar *u( const char *text )
{
    static UniChar buffers[BUFFERS][256];
    static int     next = 0;
    UniChar       *out = buffers[next = ( next + 1 ) % BUFFERS], *to = out;
    void          *from = (void *)text;
    size_t         left = strlen( text ), room = 255, lost = 0;
    memset( out, 0, sizeof( buffers[0] ) );
    if( UniUconvToUcs( utf8, &from, &left, &to, &room, &lost ) != ULS_SUCCESS ) out[0] = 0;
    return out;
}

/* And back. */
static char *a( const UniChar *text )
{
    static char buffers[BUFFERS][1024];
    static int  next = 0;
    char       *out = buffers[next = ( next + 1 ) % BUFFERS];
    void       *to = out;
    UniChar    *from = (UniChar *)text;
    size_t      left = UniStrlen( text ), room = 1023, lost = 0;
    memset( out, 0, sizeof( buffers[0] ) );
    if( UniUconvFromUcs( utf8, &from, &left, &to, &room, &lost ) != ULS_SUCCESS ) strcpy( out, "?" );
    return out;
}

static int is( const UniChar *text, const char *want ) { return text != NULL && !strcmp( a( text ), want ); }

/* An item of a locale, given back at once. */
static char *item( LocaleObject locale, LocaleItem which )
{
    UniChar *text = NULL;
    char    *copy;
    if( UniQueryLocaleItem( locale, which, &text ) != ULS_SUCCESS ) return "?";
    copy = a( text );
    return UniFreeMem( text ) == ULS_SUCCESS ? copy : "not freed";
}

static int value( LocaleObject locale, LocaleItem which )
{
    int n = -99;
    return UniQueryLocaleValue( locale, which, &n ) == ULS_SUCCESS ? n : -99;
}

static LocaleObject locale_of( const char *name )
{
    LocaleObject locale = NULL;
    return UniCreateLocaleObject( UNI_UCS_STRING_POINTER, u( name ), &locale ) == ULS_SUCCESS ? locale : NO_OBJECT;
}

static void the_users_locale( void )
{
    LocaleObject user = NULL, again = NULL;
    void        *name = NULL;
    char         line[512], *all;

    check( "the empty name is the environment's locale", UniCreateLocaleObject( UNI_MBS_STRING_POINTER, "", &user ) == ULS_SUCCESS );
    check( "its name has all six", UniQueryLocaleObject( user, LC_ALL, UNI_MBS_STRING_POINTER, &name ) == ULS_SUCCESS );
    all = (char *)name;
    check( "words are one locale's, money and dates another's", !strcmp( all, "zh_TW zh_TW ja_JP ja_JP ja_JP zh_TW" ) );
    check( "the name makes the same locale", UniCreateLocaleObject( UNI_MBS_STRING_POINTER, all, &again ) == ULS_SUCCESS
        && !strcmp( item( again, LOCI_sMonthName1 ), "1月" ) && !strcmp( item( again, LOCI_sYesString ), "是" ) );
    check( "its memory goes back once", UniFreeMem( name ) == ULS_SUCCESS && UniFreeMem( name ) == ULS_BADOBJECT );
    check( "a stranger's memory does not", UniFreeMem( line ) == ULS_BADOBJECT );

    sprintf( line, "%s, %s: %s, %s, %s\r\n", item( user, LOCI_sLanguage ), item( user, LOCI_sCountry ),
             item( user, LOCI_sDayName6 ), item( user, LOCI_sLongDate ), item( user, LOCI_sCurrency ) );
    write_stdout( line );
    check( "the line in two languages", !strcmp( line, "中文, 日本: 土曜日, %Y年%m月%d日, ¥\r\n" ) );
    check( "the locale object goes back", UniFreeLocaleObject( again ) == ULS_SUCCESS && UniFreeLocaleObject( again ) == ULS_BADOBJECT );
    UniFreeLocaleObject( user );
}

static void other_locales( void )
{
    LocaleObject   de = locale_of( "de_DE.UTF-8" ), none = NULL;
    LocaleToken    token = 0;
    UNILCONV      *info = NULL;
    UniChar       *name = NULL, small[8], *list, *p;
    void          *text = NULL;
    int            n = 0;

    check( "a locale by its name", de != NO_OBJECT && !strcmp( item( de, LOCI_sName ), "de_DE" ) );
    check( "its days, months and formats", !strcmp( item( de, LOCI_sDayName7 ), "Sonntag" ) && !strcmp( item( de, LOCI_sAbbrevMonthName3 ), "Mär" )
        && !strcmp( item( de, LOCI_sShortDate ), "%d.%m.%Y" ) && !strcmp( item( de, LOCI_sTimeFormat ), "%H:%M:%S" ) );
    check( "its numbers", value( de, LOCI_iCountry ) == 49 && value( de, LOCI_iFirstDayOfWeek ) == 0 && value( de, LOCI_iCodepage ) == 850 );
    check( "no item", UniQueryLocaleItem( de, 0, &name ) == ULS_INVALID && UniQueryLocaleValue( de, LOCI_MAXITEM + 1, &n ) == ULS_BADOBJECT );
    check( "how it writes money", UniQueryLocaleInfo( de, &info ) == ULS_SUCCESS && is( info->decimal_point, "," ) && is( info->thousands_sep, "." )
        && info->grouping[0] == 3 && info->grouping[1] == 0 && is( info->int_curr_symbol, "EUR " ) && is( info->currency_symbol, "€" )
        && info->frac_digits == 2 && info->p_cs_precedes == 0 && info->p_sep_by_space == 1 && is( info->debit_sign, "DB" ) && is( info->right_parenthesis, ")" ) );
    check( "that goes back by its own call", UniFreeMem( info ) == ULS_BADOBJECT && UniFreeLocaleInfo( info ) == ULS_SUCCESS );
    check( "no locale", UniCreateLocaleObject( UNI_UCS_STRING_POINTER, u( "xx_XX" ), &none ) == ULS_UNSUPPORTED
        && UniCreateLocaleObject( UNI_UCS_STRING_POINTER, u( "a locale" ), &none ) == ULS_INVALID );
    check( "NULL is UNIV", !strcmp( item( NULL, LOCI_sName ), "UNIV" ) && !strcmp( item( NULL, LOCI_sDecimal ), "." ) );

    check( "a token and back", UniLocaleStrToToken( UNI_MBS_STRING_POINTER, "de", &token ) == ULS_SUCCESS
        && UniLocaleTokenToStr( token, UNI_UCS_STRING_POINTER, &text ) == ULS_SUCCESS && is( (UniChar *)text, "de_DE" ) && UniFreeMem( text ) == ULS_SUCCESS );
    check( "a country's locale", UniMapCtryToLocale( 81, small, 8 ) == ULS_SUCCESS && is( small, "ja_JP" )
        && UniMapCtryToLocale( 81, small, 5 ) == ULS_BUFFERFULL && UniMapCtryToLocale( 0, small, 8 ) == ULS_INVALID );
    check( "a country's name for this reader", UniQueryCountryName( u( "DE" ), u( "zh" ), &name ) == ULS_SUCCESS && is( name, "德國" ) );
    UniFreeMem( name );
    check( "a language's name", UniQueryLanguageName( u( "ja" ), u( "fr" ), &name ) == ULS_SUCCESS && is( name, "japonais" ) );
    UniFreeMem( name );

    list = (UniChar *)malloc( 2048 * sizeof( UniChar ) );
    check( "the list of locales", UniQueryLocaleList( UNI_SYSTEM_LOCALES, list, 2048 ) == ULS_SUCCESS );
    for( n = 0, p = list; *p != 0; p += UniStrlen( p ) + 1 ) {
        LocaleObject one = NULL;
        if( UniCreateLocaleObject( UNI_UCS_STRING_POINTER, p, &one ) == ULS_SUCCESS && UniFreeLocaleObject( one ) == ULS_SUCCESS ) n++;
        else n = -1000;
    }
    check( "makes a locale of each", n > 50 );
    free( list );
    UniFreeLocaleObject( de );
}

static void characters( void )
{
    AttrObject  letters = NULL;
    UNICTYPE   *type, *table = NULL;
    ULONG       count = 0;
    USHORT      kinds[4];
    size_t      at = 99;
    UniChar    *text = u( "42 台北" );

    check( "letters of any script", UniQueryAlpha( NULL, u( "é" )[0] ) && UniQueryAlpha( NULL, u( "北" )[0] ) && !UniQueryAlpha( NULL, '4' ) );
    check( "digits and case", UniQueryDigit( NULL, '7' ) && UniQueryXdigit( NULL, 'f' ) && UniQueryUpper( NULL, u( "Ж" )[0] ) && UniQueryLower( NULL, u( "ж" )[0] ) );
    check( "an attribute by its name", UniQueryChar( ' ', UniQueryAttr( u( "space" ) ) ) == 1 && UniQueryAttr( u( "nonsense" ) ) == 0 );
    check( "attribute objects", UniCreateAttrObject( NULL, u( "alpha" ), &letters ) == ULS_SUCCESS && UniQueryCharAttr( letters, 'x' ) == 1
        && UniCreateAttrObject( NULL, u( "nonsense" ), &letters ) == ULS_UNSUPPORTED );
    check( "the first that has it, and that has not", UniScanForAttr( letters, text, 5, 0, &at ) == ULS_SUCCESS && at == 3
        && UniScanForAttr( letters, text + 3, 2, 1, &at ) == ULS_NOMATCH );
    check( "it goes back", UniFreeAttrObject( letters ) == ULS_SUCCESS && UniQueryCharAttr( letters, 'x' ) == 0 );
    type = UniQueryCharType( u( "カ" )[0] );
    check( "a character's type", type != NULL && ( type->itype & CT_ALPHA ) && type->charset == CHS_KATAKANA && ( type->extend & C3_KATAKANA ) && type->bidi == C2_LEFTTORIGHT );
    check( "types of a string", UniQueryStringType( text, 4, kinds, CT_INDEX ) == ULS_SUCCESS
        && UniQueryCharTypeTable( &count, &table ) == ULS_SUCCESS && kinds[3] < count && UniQueryCharType( text[3] ) == &table[kinds[3]] );
    check( "the numbers characters stand for", UniQueryNumericValue( '9' ) == 9 && UniQueryNumericValue( 'z' ) == -1 );
}

static void strings( void )
{
    XformObject  form = NULL;
    LocaleObject turkish = locale_of( "tr" );
    UniChar      to[32], *from = u( "Größe; Straße" );
    int          in_size = -1, out_size = 32;

    check( "length, copy and joining", UniStrlen( from ) == 13 && UniStrcpy( to, from ) == to && UniStrcat( to, u( "!" ) ) == to && is( to, "Größe; Straße!" ) );
    check( "a part copied and joined", UniStrncpy( to, from, 8 ) == to && ( to[8] = 0, is( to, "Größe; S" ) ) && UniStrncat( to, from, 2 ) == to && is( to, "Größe; SGr" ) );
    check( "finding", UniStrchr( from, u( "ß" )[0] ) == from + 3 && UniStrrchr( from, u( "ß" )[0] ) == from + 11 && UniStrstr( from, u( "Str" ) ) == from + 7
        && UniStrpbrk( from, u( " ;" ) ) == from + 5 && UniStrspn( from, u( "rGö" ) ) == 3 && UniStrcspn( from, u( ";" ) ) == 5 );
    check( "comparing", UniStrcmp( from, from ) == 0 && UniStrcmp( u( "a" ), u( "b" ) ) < 0 && UniStrncmp( from, u( "Grün" ), 2 ) == 0
        && UniStrcmpi( NULL, u( "ÄÖ" ), u( "äö" ) ) == 0 && UniStrncmpi( NULL, u( "ABX" ), u( "aby" ), 2 ) == 0 );
    check( "the first token", ( UniStrcpy( to, from ), UniStrtok( to, u( "; " ) ) ) == to && is( to, "Größe" ) );
    check( "upper and lower", is( UniStrupr( to ), "GRÖßE" ) && is( UniStrlwr( to ), "größe" ) && UniToupper( u( "é" )[0] ) == u( "É" )[0] && UniTolower( 'Q' ) == 'q' );
    check( "Turkish has its own i", UniTransUpper( turkish, 'i' ) == u( "İ" )[0] && UniTransUpper( NULL, 'i' ) == 'I' && UniTransLower( turkish, 'I' ) == u( "ı" )[0] );
    check( "a transform", UniCreateTransformObject( NULL, u( "katakana" ), &form ) == ULS_SUCCESS
        && UniTransformStr( form, u( "ひらがな" ), &in_size, to, &out_size ) == ULS_SUCCESS && in_size == 4 && out_size == 4 && is( to, "ヒラガナ" ) );
    in_size = 4;
    out_size = 3;
    check( "into too little room", UniTransformStr( form, u( "ひらがな" ), &in_size, to, &out_size ) == ULS_BUFFERFULL && in_size == 3 && out_size == 3 );
    check( "that goes back", UniFreeTransformObject( form ) == ULS_SUCCESS && UniFreeTransformObject( form ) != ULS_SUCCESS );
    UniFreeLocaleObject( turkish );
}

static int written( LocaleObject locale, const char *format, const struct tm *when, const char *want )
{
    UniChar out[80];
    size_t  n = UniStrftime( locale, out, 80, u( format ), when );

    return n == UniStrlen( u( want ) ) && is( out, want );
}

static void dates( void )
{
    /* 2026-01-05 09:07:03, a Monday. */
    static const struct tm monday = { 3, 7, 9, 5, 0, 126, 1, 4, 0 };
    LocaleObject zh = locale_of( "zh_TW" ), ja = locale_of( "ja_JP" ), de = locale_of( "de_DE" ), pl = locale_of( "pl_PL" );
    UniChar      small[6], *text, *end;
    struct tm    tm = { 0, 0, 0, 0, 0, 0, 0, 0, 0 };

    check( "a date in Chinese", written( zh, "%A %x %p%I:%M", &monday, "星期一 2026/01/05 上午09:07" ) );
    check( "in Japanese", written( ja, "%c %a", &monday, "2026年01月05日 09:07:03 月" ) );
    check( "in German", written( de, "%A, %d. %B %Y, %X", &monday, "Montag, 05. Januar 2026, 09:07:03" ) );
    check( "a month in a date and alone", written( pl, "%d %B, %OB", &monday, "05 stycznia, styczeń" ) );
    check( "into too little room", UniStrftime( ja, small, 6, u( "%Y年" ), &monday ) == 5 && UniStrftime( ja, small, 5, u( "%Y年" ), &monday ) == 0 );
    text = u( "05. märz 2026, 9:07" );
    end = UniStrptime( de, text, u( "%d. %B %Y, %H" ), &tm );
    check( "a date read", end == text + 16 && tm.tm_mday == 5 && tm.tm_mon == 2 && tm.tm_year == 126 && tm.tm_hour == 9 && tm.tm_wday == 4 && tm.tm_yday == 63 );
    check( "and one that is none", UniStrptime( de, u( "5. Foo" ), u( "%d. %B" ), &tm ) == NULL );
    UniFreeLocaleObject( zh );
    UniFreeLocaleObject( ja );
    UniFreeLocaleObject( de );
    UniFreeLocaleObject( pl );
}

static void numbers( void )
{
    LocaleObject  zh = locale_of( "zh_TW" ), ja = locale_of( "ja_JP" ), de = locale_of( "de_DE" );
    UniChar       out[100], *text, *end;
    double        d = 0;
    long          l = 0;
    unsigned long ul = 0;

    check( "yen", UniStrfmon( ja, out, 100, u( "%n|%i" ), 1234567.0, -89.0 ) == 18 && is( out, "¥1,234,567|-JPY 89" ) );
    check( "New Taiwan dollars", UniStrfmon( zh, out, 100, u( "%n" ), 1234.5 ) == 11 && is( out, "NT$1,234.50" ) );
    check( "euros", UniStrfmon( de, out, 100, u( "%n|%(#6n" ), 1234.5, -89.99 ) == 25 && is( out, "1.234,50 €|(     89,99 €)" ) );
    check( "more amounts than registers", UniStrfmon( de, out, 100, u( "%!.0n %!.0n %!.0n %!.0n %!.0n %!.0n %!.0n %!.0n %!.0n %!.1n" ),
                  1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.5 ) == 22 && is( out, "1 2 3 4 5 6 7 8 9 10,5" ) );
    check( "into too little room", UniStrfmon( ja, out, 4, u( "%n" ), 1234.0 ) == -1 && UniStrfmon( ja, out, 7, u( "%n" ), 1234.0 ) == 6 );

    text = u( " -1,25e2 km" );
    check( "a number with a comma", UniStrtod( de, text, &end, &d ) == ULS_SUCCESS && d == -125.0 && end == text + 8 );
    check( "with a point", UniStrtod( ja, text, &end, &d ) == ULS_SUCCESS && d == -1.0 && end == text + 3 );
    check( "one too large", UniStrtod( NULL, u( "1e999" ), NULL, &d ) == ULS_RANGE );
    text = u( "-0x7Fz" );
    check( "integers", UniStrtol( NULL, text, &end, 0, &l ) == ULS_SUCCESS && l == -127 && end == text + 5
        && UniStrtoul( NULL, u( "777" ), NULL, 8, &ul ) == ULS_SUCCESS && ul == 511 && UniStrtol( NULL, u( "1" ), NULL, 1, &l ) == ULS_INVALID );
    check( "the largest long", UniStrtol( NULL, u( "20000000000000000000" ), NULL, 10, &l ) == ULS_RANGE && l == (long)( ~0UL >> 1 ) );
    UniFreeLocaleObject( zh );
    UniFreeLocaleObject( ja );
    UniFreeLocaleObject( de );
}

/* Sort words by a locale and say whether they come out as `want`, which has
 * them in order; by their keys if `by_key`. */
static int sorted( const char *name, const char *first, const char *second, const char *third, int by_key )
{
    LocaleObject locale = locale_of( name );
    UniChar      words[3][16], keys[3][64];
    const char  *want[3];
    int          i, j, ok = 1;

    want[0] = first;
    want[1] = second;
    want[2] = third;
    for( i = 0; i < 3; i++ ) {
        UniStrcpy( words[i], u( want[i] ) );
        ok = ok && UniStrxfrm( locale, keys[i], words[i], 64 ) < 64;
    }
    for( i = 0; i < 3; i++ ) {
        for( j = 0; j < 3; j++ ) {
            int n = by_key ? UniStrcmp( keys[i], keys[j] ) : UniStrcoll( locale, words[i], words[j] );
            ok = ok && ( n < 0 ) == ( i < j ) && ( n > 0 ) == ( i > j );
        }
    }
    UniFreeLocaleObject( locale );
    return ok;
}

static void sorting( void )
{
    check( "Chinese by strokes", sorted( "zh_TW", "一", "大", "北", 0 ) && sorted( "zh_TW", "一", "大", "北", 1 ) );
    check( "and by sounds", sorted( "zh_CN", "北", "大", "一", 0 ) && sorted( "zh_CN", "北", "大", "一", 1 ) );
    check( "Japanese", sorted( "ja_JP", "あき", "はる", "春", 0 ) && sorted( "ja_JP", "あき", "はる", "春", 1 ) );
    check( "German and Swedish", sorted( "de_DE", "Äpfel", "Birne", "Zug", 1 ) && sorted( "sv_SE", "Birne", "Zug", "Äpfel", 1 ) );
    check( "a key's length first", UniStrxfrm( NULL, NULL, u( "abc" ), 0 ) > 0 && UniStrcoll( NULL, u( "abc" ), u( "abc" ) ) == 0 );
}

/* UCONV's other calls: a codepage's name, whole strings, attributes. */
static void conversion_objects( void )
{
    uconv_attribute_t attr;
    udcrange_t        ranges[32];
    UniChar           ucs[16];
    char              bytes[16], first[256], other[256];
    UconvObject       obj = NULL;

    check( "a codepage's name", UniMapCpToUcsCp( 932, ucs, 16 ) == ULS_SUCCESS && is( ucs, "IBM-932" ) );
    check( "... with no room", UniMapCpToUcsCp( 932, ucs, 7 ) == ULS_BUFFERFULL );
    if( UniCreateUconvObject( ucs, &obj ) != ULS_SUCCESS ) return;
    check( "a string to UniChars", UniStrToUcs( obj, ucs, "a\x93\xfa", 16 ) == ULS_SUCCESS && is( ucs, "a日" ) );
    check( "... and back", UniStrFromUcs( obj, bytes, ucs, 16 ) == ULS_SUCCESS && !strcmp( bytes, "a\x93\xfa" ) );
    check( "... with no room for half a character", UniStrFromUcs( obj, bytes, ucs, 2 ) == ULS_BUFFERFULL && bytes[0] == 'a' );
    memset( ranges, 0xAA, sizeof( ranges ) );
    check( "what a codepage is", UniQueryUconvObject( obj, &attr, sizeof( attr ), first, other, ranges ) == ULS_SUCCESS
           && attr.version == 0 && attr.mb_max_len == 2 && first[0x93] == 2 && first['a'] == 1 && other[0xfa] != 0 && ranges[31].last == 0 );
    attr.subchar_len = 1;
    attr.subchar[0] = '#';
    check( "its substitution character set", UniSetUconvObject( obj, &attr ) == ULS_SUCCESS );
    memset( &attr, 0, sizeof( attr ) );
    check( "... and read back", UniQueryUconvObject( obj, &attr, sizeof( attr ), NULL, NULL, NULL ) == ULS_SUCCESS
           && attr.subchar_len == 1 && attr.subchar[0] == '#' );
    UniFreeUconvObject( obj );
}

int main( void )
{
    static UniChar name[] = { 'U', 'T', 'F', '-', '8', 0 };
    char           line[80];

    check( "UTF-8 for what is shown", UniCreateUconvObject( name, &utf8 ) == ULS_SUCCESS );
    the_users_locale();
    other_locales();
    characters();
    strings();
    dates();
    numbers();
    sorting();
    conversion_objects();
    UniFreeUconvObject( utf8 );

    sprintf( line, "uni_test: done %d/%d\r\n", n_passed, n_checks );
    write_stdout( line );
    return n_passed == n_checks ? 0 : 1;
}
