/* SPDX-License-Identifier: GPL-3.0-or-later */
/* wide.c - Warpine's small C runtime (ADR-0100 addendum 2026-12-11):
 * <inttypes.h>'s intmax_t functions and <wchar.h>'s string functions. */
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

intmax_t imaxabs(intmax_t j) { return j < 0 ? -j : j; }

imaxdiv_t imaxdiv(intmax_t numer, intmax_t denom)
{
    imaxdiv_t r = { numer / denom, numer % denom };
    return r;
}

/* intmax_t is long long for 32-bit programs and long for WE ones: both
 * 64-bit, as strtoll's and strtoull's results. */
intmax_t strtoimax(const char *s, char **end, int base) { return (intmax_t)strtoll(s, end, base); }
uintmax_t strtoumax(const char *s, char **end, int base) { return (uintmax_t)strtoull(s, end, base); }

size_t wcslen(const wchar_t *s)
{
    size_t n = 0;
    while (s[n]) n++;
    return n;
}

int wcscmp(const wchar_t *a, const wchar_t *b)
{
    while (*a && *a == *b) { a++; b++; }
    return *a < *b ? -1 : *a > *b ? 1 : 0;
}

int wcsncmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    for (; n; n--, a++, b++) {
        if (*a != *b) return *a < *b ? -1 : 1;
        if (!*a) return 0;
    }
    return 0;
}

wchar_t *wcschr(const wchar_t *s, wchar_t c)
{
    for (;; s++) {
        if (*s == c) return (wchar_t *)s;
        if (!*s) return NULL;
    }
}

wchar_t *wmemchr(const wchar_t *s, wchar_t c, size_t n)
{
    for (; n; n--, s++) if (*s == c) return (wchar_t *)s;
    return NULL;
}

int wmemcmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    for (; n; n--, a++, b++) if (*a != *b) return *a < *b ? -1 : 1;
    return 0;
}

wchar_t *wmemcpy(wchar_t *dst, const wchar_t *src, size_t n) { return memcpy(dst, src, n * sizeof *dst); }
wchar_t *wmemmove(wchar_t *dst, const wchar_t *src, size_t n) { return memmove(dst, src, n * sizeof *dst); }

wchar_t *wmemset(wchar_t *dst, wchar_t c, size_t n)
{
    for (size_t i = 0; i < n; i++) dst[i] = c;
    return dst;
}
