/* SPDX-License-Identifier: GPL-3.0-or-later
 * tests/sdk_macros.c - every standard macro the SDK's C headers make from
 * the compiler's own predefined ones, used (compiled only, as C and C++, by
 * sdk_macros_expand_with_gcc_and_clang): a macro over a name one compiler
 * does not predefine passes an #include and fails only where a program uses
 * it (UINT32_C with clang 19, WCHAR_MIN with every clang). */
#include <stdint.h>
#include <limits.h>
#include <float.h>
#include <wchar.h>
#include <stddef.h>
#include <inttypes.h>
#include <math.h>
#include <stdarg.h>
#include <stdlib.h>
#include <stdio.h>
#include <errno.h>
#include <setjmp.h>
#include <assert.h>
long long v[] = { INT8_MIN,INT8_MAX,INT16_MIN,INT16_MAX,INT32_MIN,INT32_MAX,INT64_MIN,INT64_MAX,
 (long long)UINT8_MAX,UINT16_MAX,UINT32_MAX,(long long)UINT64_MAX,INTMAX_MIN,INTMAX_MAX,(long long)UINTMAX_MAX,
 INTPTR_MIN,INTPTR_MAX,(long long)UINTPTR_MAX,(long long)SIZE_MAX,PTRDIFF_MIN,PTRDIFF_MAX,WCHAR_MIN,WCHAR_MAX,
 INT8_C(1),INT16_C(1),INT32_C(1),INT64_C(1),UINT8_C(1),UINT16_C(1),UINT32_C(1),UINT64_C(1),INTMAX_C(1),UINTMAX_C(1),
 WINT_MIN,WINT_MAX,
 (long long)INT_LEAST8_MIN,(long long)INT_LEAST8_MAX,(long long)UINT_LEAST8_MAX,(long long)INT_LEAST16_MIN,(long long)INT_LEAST16_MAX,(long long)UINT_LEAST16_MAX,(long long)INT_LEAST32_MIN,(long long)INT_LEAST32_MAX,(long long)UINT_LEAST32_MAX,(long long)INT_LEAST64_MIN,(long long)INT_LEAST64_MAX,(long long)UINT_LEAST64_MAX,
 (long long)INT_FAST8_MIN,(long long)INT_FAST8_MAX,(long long)UINT_FAST8_MAX,(long long)INT_FAST16_MIN,(long long)INT_FAST16_MAX,(long long)UINT_FAST16_MAX,(long long)INT_FAST32_MIN,(long long)INT_FAST32_MAX,(long long)UINT_FAST32_MAX,(long long)INT_FAST64_MIN,(long long)INT_FAST64_MAX,(long long)UINT_FAST64_MAX,
 SIG_ATOMIC_MIN,SIG_ATOMIC_MAX,
 CHAR_BIT,CHAR_MIN,CHAR_MAX,INT_MIN,INT_MAX,LONG_MIN,LONG_MAX,LLONG_MIN,LLONG_MAX };
#ifndef __cplusplus
_Static_assert(sizeof(UINT64_C(1))==8 && sizeof(INT32_C(1))==4 && UINT32_C(0)-1>0, "width");
_Static_assert(WCHAR_MIN == ((wchar_t)-1 < 0 ? -WCHAR_MAX - 1 : 0), "WCHAR_MIN is wchar_t's");
_Static_assert(_Generic(UINTMAX_C(1), uintmax_t:1, default:0), "uintmax type");
_Static_assert(_Generic(INT64_C(1), int64_t:1, default:0), "int64 type");
_Static_assert(_Generic(UINT64_C(1), uint64_t:1, default:0), "uint64 type");
#endif
#if UINT32_C(5) != 5 || INT64_C(7) < 0 || WCHAR_MAX < 1 || WCHAR_MIN > 0 || WINT_MIN > 0 || SIG_ATOMIC_MIN > 0 || INT32_MAX != 2147483647
#error "not usable in #if"
#endif
double d(double x){ return x+HUGE_VAL+INFINITY+NAN+DBL_MAX+FLT_EPSILON+(double)LDBL_MAX+isnan(x)+isinf(x)+isfinite(x)+signbit(x)+fpclassify(x)+isnormal(x)+isless(x,1)+isunordered(x,1); }
int p(char *b){ return snprintf(b,9,"%" PRId64 "%" PRIu32 "%" PRIxPTR "%" PRIdMAX, (int64_t)1,(uint32_t)1,(uintptr_t)1,(intmax_t)1); }
