/* SPDX-License-Identifier: GPL-3.0-or-later */
/* wchar.h - Warpine's small C runtime (ADR-0100 addendum 2026-12-11):
 * the wide-character types and the string functions that need no locale
 * (ISO C99 7.24.4.4, 7.24.4.6), which C++ libraries include even when
 * built without wide characters. wchar_t is the compiler's (4 bytes with
 * GCC and clang's defaults); there is no wide stream or multibyte
 * conversion yet. */
#ifndef WARPINE_WCHAR_H
#define WARPINE_WCHAR_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef __WINT_TYPE__ wint_t;
/* The state of a multibyte conversion (no conversion uses it yet); also
 * <uchar.h>'s. */
#ifndef WARPINE_MBSTATE_T
#define WARPINE_MBSTATE_T
typedef struct { unsigned int count; unsigned int value; } mbstate_t;
#endif

#define WEOF      ((wint_t)-1)
#ifndef WCHAR_MIN
#  define WCHAR_MIN __WCHAR_MIN__
#  define WCHAR_MAX __WCHAR_MAX__
#endif

size_t wcslen(const wchar_t *s);
int wcscmp(const wchar_t *a, const wchar_t *b);
int wcsncmp(const wchar_t *a, const wchar_t *b, size_t n);
wchar_t *wcschr(const wchar_t *s, wchar_t c);
wchar_t *wmemchr(const wchar_t *s, wchar_t c, size_t n);
int wmemcmp(const wchar_t *a, const wchar_t *b, size_t n);
wchar_t *wmemcpy(wchar_t *dst, const wchar_t *src, size_t n);
wchar_t *wmemmove(wchar_t *dst, const wchar_t *src, size_t n);
wchar_t *wmemset(wchar_t *dst, wchar_t c, size_t n);

#ifdef __cplusplus
}
#endif

#endif
