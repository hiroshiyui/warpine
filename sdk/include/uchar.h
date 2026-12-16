/* SPDX-License-Identifier: GPL-3.0-or-later */
/* uchar.h - Warpine's small C runtime (round eight T5): C11's Unicode
 * character types (ISO C11 7.28). mbstate_t is <wchar.h>'s too; char16_t and
 * char32_t are C++'s own keywords. The conversion functions (mbrtoc16 …)
 * are not there yet: no multibyte conversion is. libc++ finds mbstate_t
 * here when it is built without wide characters. */
#ifndef WARPINE_UCHAR_H
#define WARPINE_UCHAR_H

#include <stddef.h>
#include <stdint.h>

/* As <wchar.h> declares it (not included: libc++'s <wchar.h> refuses
 * itself when it is built without wide characters). */
#ifndef WARPINE_MBSTATE_T
#define WARPINE_MBSTATE_T
typedef struct { unsigned int count; unsigned int value; } mbstate_t;
#endif

#ifndef __cplusplus
typedef uint_least16_t char16_t;
typedef uint_least32_t char32_t;
#endif

#endif
