/* SPDX-License-Identifier: GPL-3.0-or-later */
/* scanf.c - Warpine's small C runtime (ADR-0101): the scanf family.
 * Conversions d i u o x X s c [ ] n % and e f g (by strtod), with widths,
 * `*` and the length modifiers hh h l ll; whitespace in the format skips
 * any whitespace, other characters must match.
 *
 * One engine reads from a source (round nine T3): a string for sscanf, a
 * stream for fscanf / scanf. A number's characters are taken while they
 * can still make one, then converted; the string source steps back over
 * any the conversion did not use, a stream (one character of push-back,
 * ungetc) keeps them consumed, as C99 7.19.6.2's note on push-back allows. */
#include <stdio.h>
#include <stdlib.h>
#include <stdarg.h>
#include <ctype.h>
#include <string.h>
#include <limits.h>
#include "libc_internal.h"

enum { LEN_INT, LEN_CHAR, LEN_SHORT, LEN_LONG, LEN_LLONG };

/* Where the characters come from: `s` for a string, else `f`. */
struct source {
    const char *s;
    FILE *f;
    long count;          /* characters read so far, for %n */
};

static int get(struct source *src)
{
    int c;
    if (src->f) c = fgetc(src->f);
    else c = *src->s ? (unsigned char)*src->s++ : EOF;
    if (c != EOF) src->count++;
    return c;
}

static void unget(struct source *src, int c)
{
    if (c == EOF) return;
    if (src->f) ungetc(c, src->f);
    else src->s--;
    src->count--;
}

/* Step back over `n` characters a conversion did not use (a string only). */
static void retreat(struct source *src, size_t n)
{
    if (src->f || !n) return;
    src->s -= n;
    src->count -= (long)n;
}

static int peek(struct source *src)
{
    int c = get(src);
    unget(src, c);
    return c;
}

static void skip_space(struct source *src)
{
    int c;
    while ((c = get(src)) != EOF && isspace(c)) {}
    unget(src, c);
}

static void store_int(va_list *ap, int len, unsigned long long v)
{
    switch (len) {
    case LEN_CHAR:  *va_arg(*ap, signed char *) = (signed char)v; break;
    case LEN_SHORT: *va_arg(*ap, short *) = (short)v; break;
    case LEN_LONG:  *va_arg(*ap, long *) = (long)v; break;
    case LEN_LLONG: *va_arg(*ap, long long *) = (long long)v; break;
    default:        *va_arg(*ap, int *) = (int)v; break;
    }
}

static int is_digit_of(int c, int base)
{
    if (base == 16) return isxdigit(c);
    if (base == 8) return c >= '0' && c <= '7';
    return isdigit(c);
}

/* An integer's characters, at most `limit`, into tmp (NUL-ended); its
 * length. *base 0 (%i) becomes the base the prefix names. */
static size_t take_integer(struct source *src, char *tmp, size_t limit, int *base)
{
    size_t k = 0;
    int c = get(src);
    if (k < limit && (c == '+' || c == '-')) { tmp[k++] = (char)c; c = get(src); }
    if (k < limit && c == '0' && (*base == 0 || *base == 16)) {
        tmp[k++] = (char)c;
        c = get(src);
        if (k < limit && (c == 'x' || c == 'X')) { tmp[k++] = (char)c; c = get(src); *base = 16; }
        else if (*base == 0) *base = 8;
    }
    if (*base == 0) *base = 10;
    while (k < limit && c != EOF && is_digit_of(c, *base)) { tmp[k++] = (char)c; c = get(src); }
    unget(src, c);
    tmp[k] = '\0';
    return k;
}

/* A floating-point number's characters (a decimal one, or inf / nan
 * spelled out), at most `limit`, into tmp; its length. */
static size_t take_float(struct source *src, char *tmp, size_t limit)
{
    size_t k = 0;
    int c = get(src);
    if (k < limit && (c == '+' || c == '-')) { tmp[k++] = (char)c; c = get(src); }
    if (c != EOF && isalpha(c) && c != 'e' && c != 'E') {
        while (k < limit && c != EOF && isalpha(c)) { tmp[k++] = (char)c; c = get(src); }
    } else {
        while (k < limit && c != EOF && isdigit(c)) { tmp[k++] = (char)c; c = get(src); }
        if (k < limit && c == (unsigned char)__libc_point()) {
            tmp[k++] = (char)c;
            c = get(src);
            while (k < limit && c != EOF && isdigit(c)) { tmp[k++] = (char)c; c = get(src); }
        }
        if (k < limit && (c == 'e' || c == 'E')) {
            tmp[k++] = (char)c;
            c = get(src);
            if (k < limit && (c == '+' || c == '-')) { tmp[k++] = (char)c; c = get(src); }
            while (k < limit && c != EOF && isdigit(c)) { tmp[k++] = (char)c; c = get(src); }
        }
    }
    unget(src, c);
    tmp[k] = '\0';
    return k;
}

/* A %[ set: the format after '[', its characters marked in `in`; where
 * the format goes on after ']', or NULL for a set without its end. */
static const char *parse_set(const char *fmt, unsigned char in[256])
{
    int negate = 0;
    if (*fmt == '^') { negate = 1; fmt++; }
    memset(in, 0, 256);
    /* A ']' first is one of the set's characters. */
    if (*fmt == ']') { in[']'] = 1; fmt++; }
    for (; *fmt && *fmt != ']'; fmt++) {
        if (fmt[1] == '-' && fmt[2] && fmt[2] != ']' && (unsigned char)fmt[2] >= (unsigned char)fmt[0]) {
            for (int c = (unsigned char)fmt[0]; c <= (unsigned char)fmt[2]; c++) in[c] = 1;
            fmt += 2;
        } else {
            in[(unsigned char)*fmt] = 1;
        }
    }
    if (!*fmt) return NULL;
    if (negate) for (int c = 0; c < 256; c++) in[c] = !in[c];
    return fmt + 1;
}

static int scan(struct source *src, const char *fmt, va_list args)
{
    va_list ap;
    va_copy(ap, args);
    int assigned = 0, converted_any = 0;
    char tmp[128];

    for (; *fmt; fmt++) {
        if (isspace((unsigned char)*fmt)) {
            skip_space(src);
            continue;
        }
        if (*fmt != '%' || fmt[1] == '%') {
            if (*fmt == '%') { fmt++; skip_space(src); }
            int c = get(src);
            if (c != (unsigned char)*fmt) {
                unget(src, c);
                if (c == EOF && !converted_any) assigned = EOF;
                break;
            }
            continue;
        }
        fmt++;
        int suppress = 0, width = 0, len = LEN_INT;
        if (*fmt == '*') { suppress = 1; fmt++; }
        for (; isdigit((unsigned char)*fmt); fmt++)
            width = width > (INT_MAX - 9) / 10 ? INT_MAX : width * 10 + (*fmt - '0');
        if (*fmt == 'h') { len = LEN_SHORT; if (*++fmt == 'h') { len = LEN_CHAR; fmt++; } }
        else if (*fmt == 'l') { len = LEN_LONG; if (*++fmt == 'l') { len = LEN_LLONG; fmt++; } }
        char conv = *fmt;
        if (!conv) break;

        if (conv == 'n') {
            if (!suppress) store_int(&ap, len, (unsigned long long)src->count);
            continue;
        }
        if (conv != 'c' && conv != '[')
            skip_space(src);
        if (peek(src) == EOF) { if (!converted_any) assigned = EOF; break; }

        if (conv == 'c') {
            int n = width ? width : 1;
            char *out = suppress ? NULL : va_arg(ap, char *);
            int k = 0, c = 0;
            while (k < n && (c = get(src)) != EOF) { if (out) out[k] = (char)c; k++; }
            if (k < n) break;
            if (out) assigned++;
            converted_any = 1;
            continue;
        }
        if (conv == 's' || conv == '[') {
            unsigned char in[256];
            if (conv == '[') {
                const char *after = parse_set(fmt + 1, in);
                if (!after) break;
                fmt = after - 1;
            } else {
                for (int c = 0; c < 256; c++) in[c] = c && !isspace(c);
            }
            char *out = suppress ? NULL : va_arg(ap, char *);
            int n = 0, c;
            while ((!width || n < width) && (c = get(src)) != EOF) {
                if (!in[(unsigned char)c]) { unget(src, c); break; }
                if (out) out[n] = (char)c;
                n++;
            }
            if (n == 0) break;
            if (out) { out[n] = '\0'; assigned++; }
            converted_any = 1;
            continue;
        }

        /* Numbers: their characters (at most `width`), then converted. */
        size_t limit = width ? (size_t)width : sizeof tmp - 1;
        if (limit > sizeof tmp - 1) limit = sizeof tmp - 1;
        char *end;
        size_t taken;
        if (conv == 'e' || conv == 'f' || conv == 'g' || conv == 'E' || conv == 'G') {
            taken = take_float(src, tmp, limit);
            double d = strtod(tmp, &end);
            if (end == tmp) { retreat(src, taken); break; }
            if (!suppress) {
                if (len == LEN_LONG) *va_arg(ap, double *) = d;
                else *va_arg(ap, float *) = (float)d;
                assigned++;
            }
        } else {
            int base;
            switch (conv) {
            case 'd': case 'u': base = 10; break;
            case 'i': base = 0; break;
            case 'o': base = 8; break;
            case 'x': case 'X': base = 16; break;
            default: va_end(ap); return assigned;
            }
            int signed_conv = conv == 'd' || conv == 'i';
            taken = take_integer(src, tmp, limit, &base);
            unsigned long long v = signed_conv ? (unsigned long long)strtoll(tmp, &end, base)
                                               : strtoull(tmp, &end, base);
            if (end == tmp) { retreat(src, taken); break; }
            if (!suppress) { store_int(&ap, len, v); assigned++; }
        }
        retreat(src, taken - (size_t)(end - tmp));
        converted_any = 1;
    }
    va_end(ap);
    return assigned;
}

int vsscanf(const char *str, const char *fmt, va_list args)
{
    struct source src = { str, NULL, 0 };
    return scan(&src, fmt, args);
}

int sscanf(const char *str, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vsscanf(str, fmt, ap);
    va_end(ap);
    return n;
}

int vfscanf(FILE *f, const char *fmt, va_list args)
{
    struct source src = { NULL, f, 0 };
    __libc_lock_stream(f);
    int n = scan(&src, fmt, args);
    __libc_unlock_stream(f);
    return n;
}

int fscanf(FILE *f, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfscanf(f, fmt, ap);
    va_end(ap);
    return n;
}

int vscanf(const char *fmt, va_list args)
{
    return vfscanf(stdin, fmt, args);
}

int scanf(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfscanf(stdin, fmt, ap);
    va_end(ap);
    return n;
}
