/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/unidef.h - locales, characters and strings of UniChars: LIBUNI.DLL,
 * the other half of Universal Language Support beside UCONV (ADR-0234).
 *
 * Written from IBM's public Unicode Functions reference; the numbers are
 * Open Watcom's. A program includes <unidef.h>, as with IBM's Toolkit:
 * <os2.h> does not, because LANG and LC_ALL mean something else to C.
 *
 * A UniChar is a unit of UTF-16. The objects are handles: a program passes
 * them back and does not look into them. What a call hands out (an item, a
 * name) goes back with UniFreeMem, a UniLconv with UniFreeLocaleInfo.
 *
 * The calls for a user's own locales are not there (ADR-0235): each user
 * chooses every category alone. */
#ifndef WARPINE_OS2_UNIDEF_H
#define WARPINE_OS2_UNIDEF_H

#include <time.h>
#include <os2/uconv.h>
#include <os2/ulserrno.h>
#include <os2/ulsitem.h>

#ifdef __cplusplus
extern "C" {
#endif

/* How a locale is told. */
#define UNI_TOKEN_POINTER      1
#define UNI_MBS_STRING_POINTER 2
#define UNI_UCS_STRING_POINTER 3

/* UniQueryLocaleList's. */
#define UNI_SYSTEM_LOCALES     1
#define UNI_USER_LOCALES       2

/* The categories of a locale object; the C library numbers its own. */
#undef LANG
#undef LC_ALL
#undef LC_COLLATE
#undef LC_CTYPE
#undef LC_NUMERIC
#undef LC_MONETARY
#undef LC_TIME
#undef LC_MESSAGES
#define LANG            (-2)
#define LC_ALL          (-1)
#define LC_COLLATE      0
#define LC_CTYPE        1
#define LC_NUMERIC      2
#define LC_MONETARY     3
#define LC_TIME         4
#define LC_MESSAGES     5
#define N_LC_CATEGORIES 6
#define ULS_LNAMEMAX    32

/* What a character is: UNICTYPE's itype, and UniQueryChar's. */
#define CT_UPPER             0x0001
#define CT_LOWER             0x0002
#define CT_DIGIT             0x0004
#define CT_SPACE             0x0008
#define CT_PUNCT             0x0010
#define CT_CNTRL             0x0020
#define CT_BLANK             0x0040
#define CT_XDIGIT            0x0080
#define CT_ALPHA             0x0100
#define CT_ALNUM             0x0200
#define CT_GRAPH             0x0400
#define CT_PRINT             0x0800
#define CT_NUMBER            0x1000
#define CT_SYMBOL            0x2000
#define CT_ASCII             0x8000

#define C1_UPPER             CT_UPPER
#define C1_LOWER             CT_LOWER
#define C1_DIGIT             CT_DIGIT
#define C1_SPACE             CT_SPACE
#define C1_PUNCT             CT_PUNCT
#define C1_CNTRL             CT_CNTRL
#define C1_BLANK             CT_BLANK
#define C1_XDIGIT            CT_XDIGIT
#define C1_ALPHA             CT_ALPHA

/* The direction it is written in: bidi. */
#define C2_NOTAPPLICABLE     0x00
#define C2_LEFTTORIGHT       0x01
#define C2_RIGHTTOLEFT       0x02
#define C2_EUROPENUMBER      0x03
#define C2_EUROPESEPARATOR   0x04
#define C2_EUROPETERMINATOR  0x05
#define C2_ARABICNUMBER      0x06
#define C2_COMMONSEPARATOR   0x07
#define C2_BLOCKSEPARATOR    0x08
#define C2_WHITESPACE        0x0A
#define C2_OTHERNEUTRAL      0x0B
#define C2_MIRRORED          0x0C

/* The script or kind of sign it belongs to: charset. */
#define CHS_NONCHAR          0x00
#define CHS_OTHER            0x01
#define CHS_LATIN            0x02
#define CHS_CYRILLIC         0x03
#define CHS_ARABIC           0x04
#define CHS_GREEK            0x05
#define CHS_HEBREW           0x06
#define CHS_THAI             0x07
#define CHS_KATAKANA         0x08
#define CHS_HIRAGANA         0x09
#define CHS_HANGUEL          0x0a
#define CHS_BOPOMOFO         0x0b
#define CHS_DEVANAGARI       0x0c
#define CHS_TELUGU           0x0d
#define CHS_BENGALI          0x0e
#define CHS_GUJARATI         0x0f
#define CHS_GURMUKHI         0x10
#define CHS_TAMIL            0x11
#define CHS_LAO              0x12
#define CHS_PUNCTSTART       0x20
#define CHS_PUNCTEND         0x21
#define CHS_DINGBAT          0x22
#define CHS_MATH             0x23
#define CHS_APL              0x24
#define CHS_ARROW            0x25
#define CHS_BOX              0x26
#define CHS_DASH             0x27
#define CHS_CURRENCY         0x28
#define CHS_FRACTION         0x29
#define CHS_LINESEP          0x2a
#define CHS_USERDEF          0x2b

/* More of it: extend. */
#define C3_NONSPACING        0x0001
#define C3_DIACRITIC         0x0002
#define C3_NSDIACRITIC       0x0003
#define C3_VOWELMARK         0x0004
#define C3_NSVOWEL           0x0005
#define C3_SYMBOL            0x0008
#define C3_KATAKANA          0x0010
#define C3_HIRAGANA          0x0020
#define C3_HALFWIDTH         0x0040
#define C3_FULLWIDTH         0x0080
#define C3_IDEOGRAPH         0x0100
#define C3_KASHIDA           0x0200
#define C3_ALPHA             0x8000
#define C3_MASK              0x83FF

/* The code pages that have it: codepage. */
#define CCP_437              0x0001
#define CCP_850              0x0002
#define CCP_SYMB             0x0004
#define CCP_1252             0x0008
#define CCP_1250             0x0010
#define CCP_1251             0x0020
#define CCP_1254             0x0040
#define CCP_1257             0x0080

/* Which of these UniQueryStringType tells. */
#define CT_ITYPE             1
#define CT_BIDI              2
#define CT_CHARSET           3
#define CT_EXTENDED          4
#define CT_CODEPAGE          5
#define CT_INDEX             6
#define CT_CTYPE1            7
#define CT_CTYPE2            8
#define CT_CTYPE3            9

#ifndef RC_INVOKED

typedef int          ulsBool;
typedef void        *LocaleObject;
typedef unsigned int LocaleToken;
typedef void        *AttrObject;
typedef void        *XformObject;
typedef ULONG        LocaleItem;

/* How a locale writes numbers and money. A grouping ends with 0 (the last
 * group again) or -1 (no more groups); a number that is -1 is not known. */
typedef struct UniLconv {
    UniChar *decimal_point;
    UniChar *thousands_sep;
    short   *grouping;
    UniChar *int_curr_symbol;
    UniChar *currency_symbol;
    UniChar *mon_decimal_point;
    UniChar *mon_thousands_sep;
    short   *mon_grouping;
    UniChar *positive_sign;
    UniChar *negative_sign;
    short    int_frac_digits;
    short    frac_digits;
    short    p_cs_precedes;
    short    p_sep_by_space;
    short    n_cs_precedes;
    short    n_sep_by_space;
    short    p_sign_posn;
    short    n_sign_posn;
    short    os2_mondecpt;
    short    reserved;
    UniChar *debit_sign;
    UniChar *credit_sign;
    UniChar *left_parenthesis;
    UniChar *right_parenthesis;
} UNILCONV;

typedef struct _UNICTYPE {
    USHORT itype;       /* CT_* */
    CHAR   bidi;        /* C2_* */
    CHAR   charset;     /* CHS_* */
    USHORT extend;      /* C3_* */
    USHORT codepage;    /* CCP_* */
} UNICTYPE;

/* Locales. */
int APIENTRY UniCreateLocaleObject(int type, const void *spec, LocaleObject *locale);
int APIENTRY UniQueryLocaleObject(LocaleObject locale, int category, int type, void **name);
int APIENTRY UniFreeLocaleObject(LocaleObject locale);
int APIENTRY UniFreeMem(void *memory);
int APIENTRY UniLocaleStrToToken(int type, const void *name, LocaleToken *token);
int APIENTRY UniLocaleTokenToStr(LocaleToken token, int type, void **name);
int APIENTRY UniQueryLocaleInfo(LocaleObject locale, UNILCONV **info);
int APIENTRY UniFreeLocaleInfo(UNILCONV *info);
int APIENTRY UniQueryLocaleItem(LocaleObject locale, LocaleItem item, UniChar **text);
int APIENTRY UniQueryLocaleValue(LocaleObject locale, LocaleItem item, int *value);
int APIENTRY UniMapCtryToLocale(ULONG country, UniChar *name, size_t n);
int APIENTRY UniQueryLocaleList(int which, UniChar *list, int n);
int APIENTRY UniQueryLanguageName(UniChar *language, UniChar *isolang, UniChar **name);
int APIENTRY UniQueryCountryName(UniChar *country, UniChar *isolang, UniChar **name);

/* Dates and times. UniStrftime gives the characters written before the NUL,
 * 0 when they do not fit; UniStrptime what follows the last one it read,
 * NULL when the text is not as the format says. */
size_t APIENTRY UniStrftime(const LocaleObject locale, UniChar *out, size_t n, const UniChar *format, const struct tm *tm);
UniChar * APIENTRY UniStrptime(const LocaleObject locale, const UniChar *s, const UniChar *format, struct tm *tm);

/* Numbers, with the locale's decimal sign. *end is what follows the number,
 * the beginning when there is none (then 0). */
int APIENTRY UniStrtod(const LocaleObject locale, const UniChar *s, UniChar **end, double *result);
int APIENTRY UniStrtol(const LocaleObject locale, const UniChar *s, UniChar **end, int base, long *result);
int APIENTRY UniStrtoul(const LocaleObject locale, const UniChar *s, UniChar **end, int base, unsigned long *result);
/* Money: a double for each %n and %i, as POSIX's strfmon has them. The
 * characters before the NUL, or -1. */
int APIENTRY UniStrfmon(const LocaleObject locale, UniChar *out, size_t n, const UniChar *format, ...);

/* The order of texts in the locale's language, Unicode's own for NULL.
 * UniStrcmp of two keys answers as UniStrcoll of their texts; a key is good
 * until the program ends, not for a file. UniStrxfrm gives the characters
 * before the key's NUL, however many fit. */
int APIENTRY UniStrcoll(const LocaleObject locale, const UniChar *a, const UniChar *b);
size_t APIENTRY UniStrxfrm(const LocaleObject locale, UniChar *key, const UniChar *s, size_t n);

/* Characters. A NULL locale is every one. */
int APIENTRY UniQueryChar(UniChar c, ULONG attribute);
ULONG APIENTRY UniQueryAttr(UniChar *name);
ULONG APIENTRY UniQueryStringType(UniChar *s, int size, USHORT *types, int kind);
UNICTYPE * APIENTRY UniQueryCharType(UniChar c);
ULONG APIENTRY UniQueryCharTypeTable(ULONG *count, UNICTYPE **table);
int APIENTRY UniQueryNumericValue(UniChar c);
int APIENTRY UniCreateAttrObject(LocaleObject locale, const UniChar *names, AttrObject *attributes);
int APIENTRY UniQueryCharAttr(AttrObject attributes, UniChar c);
int APIENTRY UniScanForAttr(AttrObject attributes, const UniChar *s, size_t n, ulsBool inverse, size_t *offset);
int APIENTRY UniFreeAttrObject(AttrObject attributes);
int APIENTRY UniQueryAlnum(LocaleObject locale, UniChar c);
int APIENTRY UniQueryAlpha(LocaleObject locale, UniChar c);
int APIENTRY UniQueryBlank(LocaleObject locale, UniChar c);
int APIENTRY UniQueryCntrl(LocaleObject locale, UniChar c);
int APIENTRY UniQueryDigit(LocaleObject locale, UniChar c);
int APIENTRY UniQueryGraph(LocaleObject locale, UniChar c);
int APIENTRY UniQueryLower(LocaleObject locale, UniChar c);
int APIENTRY UniQueryPrint(LocaleObject locale, UniChar c);
int APIENTRY UniQueryPunct(LocaleObject locale, UniChar c);
int APIENTRY UniQuerySpace(LocaleObject locale, UniChar c);
int APIENTRY UniQueryUpper(LocaleObject locale, UniChar c);
int APIENTRY UniQueryXdigit(LocaleObject locale, UniChar c);

/* Case and transforms. */
UniChar APIENTRY UniToupper(UniChar c);
UniChar APIENTRY UniTolower(UniChar c);
UniChar APIENTRY UniTransUpper(LocaleObject locale, UniChar c);
UniChar APIENTRY UniTransLower(LocaleObject locale, UniChar c);
UniChar * APIENTRY UniStrupr(UniChar *s);
UniChar * APIENTRY UniStrlwr(UniChar *s);
int APIENTRY UniStrcmpi(LocaleObject locale, const UniChar *a, const UniChar *b);
int APIENTRY UniStrncmpi(LocaleObject locale, const UniChar *a, const UniChar *b, size_t n);
int APIENTRY UniCreateTransformObject(LocaleObject locale, const UniChar *name, XformObject *transform);
int APIENTRY UniTransformStr(XformObject transform, const UniChar *in, int *in_size, UniChar *out, int *out_size);
int APIENTRY UniFreeTransformObject(XformObject transform);

/* Strings, as the C library has them. UniStrtok finds the first token only. */
UniChar * APIENTRY UniStrcat(UniChar *to, const UniChar *from);
UniChar * APIENTRY UniStrchr(const UniChar *s, UniChar c);
int APIENTRY UniStrcmp(const UniChar *a, const UniChar *b);
UniChar * APIENTRY UniStrcpy(UniChar *to, const UniChar *from);
size_t APIENTRY UniStrcspn(const UniChar *s, const UniChar *set);
size_t APIENTRY UniStrlen(const UniChar *s);
UniChar * APIENTRY UniStrncat(UniChar *to, const UniChar *from, size_t n);
int APIENTRY UniStrncmp(const UniChar *a, const UniChar *b, size_t n);
UniChar * APIENTRY UniStrncpy(UniChar *to, const UniChar *from, size_t n);
UniChar * APIENTRY UniStrpbrk(const UniChar *s, const UniChar *set);
UniChar * APIENTRY UniStrrchr(const UniChar *s, UniChar c);
size_t APIENTRY UniStrspn(const UniChar *s, const UniChar *set);
UniChar * APIENTRY UniStrstr(const UniChar *s, const UniChar *part);
UniChar * APIENTRY UniStrtok(UniChar *s, const UniChar *separators);

#endif /* RC_INVOKED */

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_UNIDEF_H */
