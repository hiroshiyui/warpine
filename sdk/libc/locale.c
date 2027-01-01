/* SPDX-License-Identifier: GPL-3.0-or-later */
/* locale.c - Warpine's small C runtime (ADR-0235): <locale.h> on LIBUNI.
 * A program that does not call it links none of this: the functions that
 * follow the locale find these through __libc_locale (string.c), which is
 * NULL in the C locale. */
#include <locale.h>
#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unidef.h>
#include "libc_internal.h"

#define CATEGORIES (LC_MESSAGES + 1)
/* The C locale's name in LIBUNI, whose formats are the same. */
#define UNI_C "UNIV"

typedef char locale_name[ULS_LNAMEMAX + 1];

static locale_name   names[CATEGORIES] = { "C", "C", "C", "C", "C", "C" };
static LocaleObject  object;      /* the six; NULL when all are "C" */
static UconvObject   codepage;    /* the process's, once there is an object */
static struct libc_locale functions;

#define REPLACEMENT_CHARACTER 0xFFFD

/* The text in Unicode, for free(); NULL without memory. A byte that is no
 * character in the code page becomes the replacement character, so that
 * every text has its place in one order. No code page needs more units
 * than bytes. */
static UniChar *to_unicode(const char *s)
{
    size_t left = strlen(s), room = left, lost = 0;
    UniChar *text = malloc((left + 1) * sizeof *text), *to = text;
    void *from = (void *)s;
    if (!text) return NULL;
    while (left && (UniUconvToUcs(codepage, &from, &left, &to, &room, &lost) != ULS_SUCCESS || left)) {
        if (!left || !room) break;
        *to++ = REPLACEMENT_CHARACTER;
        room--;
        from = (char *)from + 1;
        left--;
    }
    *to = 0;
    return text;
}

/* The text in the code page with its NUL, if `size` bytes hold it; *lost is
 * how many characters it has not. */
static int from_unicode(const UniChar *s, char *out, size_t size, size_t *lost)
{
    size_t left = UniStrlen(s), room = size;
    *lost = 0;
    UniChar *from = (UniChar *)s;
    void *to = out;
    if (left && (UniUconvFromUcs(codepage, &from, &left, &to, &room, lost) != ULS_SUCCESS || left)) return 0;
    if (!room) return 0;
    *(char *)to = '\0';
    return 1;
}

/* No conversion of UniStrftime writes that much for each of its letters. */
#define LONGEST_CONVERSION 128
/* What %z is, with its NUL: +0900. */
#define ZONE_BYTES 6

static size_t locale_strftime(char *buf, size_t size, const char *fmt, const struct tm *tm)
{
    /* LIBUNI has no %z: the C locale's is put in first. */
    size_t n = 0;
    if (!size) { errno = ERANGE; return 0; }
    char *format = malloc(strlen(fmt) * (ZONE_BYTES / 2) + 1);
    if (!format) return 0;
    for (const char *f = fmt; *f; f++) {
        if (f[0] == '%' && f[1] == 'z') {
            n += __libc_strftime(format + n, ZONE_BYTES, "%z", tm);
            f++;
        } else {
            format[n++] = *f;
            if (f[0] == '%' && f[1]) format[n++] = *++f;
        }
    }
    format[n] = '\0';

    /* A text has no more characters than bytes. */
    size_t room = n < size / LONGEST_CONVERSION ? n * LONGEST_CONVERSION + 1 : size, written = 0, lost;
    UniChar *pattern = to_unicode(format), *text = malloc((room + 1) * sizeof *text);
    buf[0] = '\0';
    if (pattern && text) {
        /* 0 is a text of nothing too, which has its NUL. */
        text[0] = 1;
        if ((UniStrftime(object, text, room, pattern, tm) || !text[0]) && from_unicode(text, buf, size, &lost)) written = strlen(buf);
        else { buf[0] = '\0'; errno = ERANGE; }
    }
    free(text);
    free(pattern);
    free(format);
    return written;
}

static int locale_strcoll(const char *a, const char *b, int *order)
{
    UniChar *x = to_unicode(a), *y = to_unicode(b);
    int done = x && y;
    if (done) *order = UniStrcoll(object, x, y);
    free(x);
    free(y);
    return done;
}

static int locale_strxfrm(char *dst, const char *src, size_t n, size_t *len)
{
    UniChar *text = to_unicode(src), *key = NULL;
    size_t units = text ? UniStrxfrm(object, NULL, text, 0) : 0;
    int done = text && (key = malloc((units + 1) * sizeof *key)) != NULL;
    if (done) {
        /* Two bytes of the sort key to a unit, the first in the upper half;
         * none is 0, but the one an odd key ends with. */
        UniStrxfrm(object, key, text, units + 1);
        *len = units * 2;
        if (units && !(key[units - 1] & 0xFF)) --*len;
        if (*len < n) {
            for (size_t i = 0; i < *len; i++) dst[i] = (char)(i % 2 ? key[i / 2] : key[i / 2] >> 8);
            dst[*len] = '\0';
        }
    }
    free(key);
    free(text);
    return done;
}

static int is_c(const char *name) { return !strcmp(name, "C") || !strcmp(name, "POSIX"); }

/* The name of one category of `from`. */
static int name_of(LocaleObject from, int category, char *out)
{
    void *text;
    if (UniQueryLocaleObject(from, category, UNI_MBS_STRING_POINTER, &text) != ULS_SUCCESS) return 0;
    const char *name = strcmp(text, UNI_C) ? text : "C";
    int fits = strlen(name) < sizeof(locale_name);
    if (fits) strcpy(out, name);
    UniFreeMem(text);
    return fits;
}

/* One name for all six when they are the same, else the six. */
static char *all_names(locale_name *of)
{
    static char all[CATEGORIES * sizeof(locale_name)];
    int same = 1;
    for (int i = 1; i < CATEGORIES; i++) same = same && !strcmp(of[i], of[0]);
    strcpy(all, of[0]);
    for (int i = 1; !same && i < CATEGORIES; i++) {
        strcat(all, " ");
        strcat(all, of[i]);
    }
    return all;
}

/* The decimal sign, one byte in every locale of Warpine's. */
static char point_of(LocaleObject from)
{
    UniChar *text;
    char point[2] = ".";
    size_t lost;
    if (UniQueryLocaleItem(from, LOCI_sDecimal, &text) == ULS_SUCCESS) {
        if (!from_unicode(text, point, sizeof point, &lost) || lost || !point[0]) point[0] = '.';
        UniFreeMem(text);
    }
    return point[0];
}

/* Take the six names, or change nothing. */
static int take(locale_name *wanted)
{
    static const UniChar process_codepage[] = { 0 };
    LocaleObject made = NULL;
    UconvObject converter = NULL;
    const char *all = all_names(wanted);
    if (strcmp(all, "C")) {
        if (UniCreateLocaleObject(UNI_MBS_STRING_POINTER, all, &made) != ULS_SUCCESS) return 0;
        if (UniCreateUconvObject((UniChar *)process_codepage, &converter) != ULS_SUCCESS) {
            UniFreeLocaleObject(made);
            return 0;
        }
    }
    __libc_locale = NULL;
    if (object) {
        UniFreeLocaleObject(object);
        UniFreeUconvObject(codepage);
    }
    object = made;
    codepage = converter;
    memcpy(names, wanted, sizeof names);
    if (object) {
        functions.point = is_c(names[LC_NUMERIC]) ? '.' : point_of(object);
        functions.strftime = is_c(names[LC_TIME]) ? NULL : locale_strftime;
        functions.strcoll = is_c(names[LC_COLLATE]) ? NULL : locale_strcoll;
        functions.strxfrm = is_c(names[LC_COLLATE]) ? NULL : locale_strxfrm;
        __libc_locale = &functions;
    }
    return 1;
}

char *setlocale(int category, const char *name)
{
    if (category < LC_ALL || category > LC_MESSAGES) return NULL;
    if (name) {
        int first = category == LC_ALL ? 0 : category, last = category == LC_ALL ? LC_MESSAGES : category, ok = 1;
        locale_name wanted[CATEGORIES];
        memcpy(wanted, names, sizeof wanted);
        if (is_c(name)) {
            for (int i = first; i <= last; i++) strcpy(wanted[i], "C");
        } else {
            LocaleObject from;
            if (UniCreateLocaleObject(UNI_MBS_STRING_POINTER, name, &from) != ULS_SUCCESS) return NULL;
            for (int i = first; i <= last; i++) ok = ok && name_of(from, i, wanted[i]);
            UniFreeLocaleObject(from);
        }
        if (!ok || !take(wanted)) return NULL;
    }
    return category == LC_ALL ? all_names(names) : names[category];
}

/* The longest text localeconv gives, and the groups of a number. */
#define CONV_BYTES 16
#define CONV_TEXTS 8
#define CONV_GROUPS 8

/* LIBUNI's groups as C has them: the last again after a 0, none after
 * CHAR_MAX. */
static char *groups_of(const short *from, char *to)
{
    int i = 0;
    if (from) for (; i < CONV_GROUPS - 1 && from[i] > 0; i++) to[i] = (char)from[i];
    if (i && from[i] < 0) to[i++] = CHAR_MAX;
    to[i] = '\0';
    return to;
}

/* The currency's sign as the code page has it: a wide yen or won sign where
 * the usual one is missing, or the currency's three letters. */
static int currency_of(const UniChar *sign, const UniChar *letters, char *out)
{
    static const UniChar wide[][2] = { { 0xA5, 0xFFE5 }, { 0x20A9, 0xFFE6 } };
    size_t lost;
    if (from_unicode(sign, out, CONV_BYTES, &lost) && !lost) return 1;
    for (size_t i = 0; i < sizeof wide / sizeof wide[0]; i++) {
        const UniChar other[] = { wide[i][1], 0 };
        if (sign[0] == wide[i][0] && !sign[1] && from_unicode(other, out, CONV_BYTES, &lost) && !lost) return 1;
    }
    if (!from_unicode(letters, out, CONV_BYTES, &lost)) return 0;
    size_t len = strlen(out);
    if (len && out[len - 1] == ' ') out[len - 1] = '\0';
    return 1;
}

static char number_of(short n) { return n < 0 ? CHAR_MAX : (char)n; }

struct lconv *localeconv(void)
{
    static char texts[CONV_TEXTS][CONV_BYTES], groups[2][CONV_GROUPS + 1], point[] = ".", empty[] = "";
    static struct lconv conv;
    UNILCONV *from;

    memset(&conv, CHAR_MAX, sizeof conv);
    conv.decimal_point = point;
    conv.thousands_sep = conv.grouping = conv.int_curr_symbol = conv.currency_symbol = conv.mon_decimal_point = empty;
    conv.mon_thousands_sep = conv.mon_grouping = conv.positive_sign = conv.negative_sign = empty;
    if (!object || UniQueryLocaleInfo(object, &from) != ULS_SUCCESS) return &conv;

    const UniChar *all[CONV_TEXTS] = { from->decimal_point, from->thousands_sep, from->int_curr_symbol, from->currency_symbol,
                                       from->mon_decimal_point, from->mon_thousands_sep, from->positive_sign, from->negative_sign };
    char **places[CONV_TEXTS] = { &conv.decimal_point, &conv.thousands_sep, &conv.int_curr_symbol, &conv.currency_symbol,
                                  &conv.mon_decimal_point, &conv.mon_thousands_sep, &conv.positive_sign, &conv.negative_sign };
    for (int i = 0; i < CONV_TEXTS; i++) {
        size_t lost;
        int fits = places[i] == &conv.currency_symbol ? currency_of(all[i], from->int_curr_symbol, texts[i]) : from_unicode(all[i], texts[i], CONV_BYTES, &lost);
        if (fits) *places[i] = texts[i];
    }
    conv.grouping = groups_of(from->grouping, groups[0]);
    conv.mon_grouping = groups_of(from->mon_grouping, groups[1]);
    conv.int_frac_digits = number_of(from->int_frac_digits);
    conv.frac_digits = number_of(from->frac_digits);
    conv.p_cs_precedes = conv.int_p_cs_precedes = number_of(from->p_cs_precedes);
    conv.n_cs_precedes = conv.int_n_cs_precedes = number_of(from->n_cs_precedes);
    conv.p_sep_by_space = number_of(from->p_sep_by_space);
    conv.n_sep_by_space = number_of(from->n_sep_by_space);
    conv.p_sign_posn = conv.int_p_sign_posn = number_of(from->p_sign_posn);
    conv.n_sign_posn = conv.int_n_sign_posn = number_of(from->n_sign_posn);
    /* The international symbol is always apart, by its fourth character. */
    if (conv.int_curr_symbol[0]) conv.int_p_sep_by_space = conv.int_n_sep_by_space = 1;
    UniFreeLocaleInfo(from);
    return &conv;
}
