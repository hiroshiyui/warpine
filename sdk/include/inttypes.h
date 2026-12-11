/* SPDX-License-Identifier: GPL-3.0-or-later */
/* inttypes.h - Warpine's small C runtime (ADR-0100 addendum 2026-12-11):
 * printf's and scanf's conversions of <stdint.h>'s types (ISO C99
 * 7.8), and the intmax_t functions. int64_t is long long for 32-bit
 * programs and long for WE ones (LP64), as the compilers define them;
 * the SDK's printf reads both 64-bit. */
#ifndef WARPINE_INTTYPES_H
#define WARPINE_INTTYPES_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__x86_64__)
#  define WRP_PRI64  "l"
#  define WRP_PRIPTR "l"
#else
#  define WRP_PRI64  "ll"
#  define WRP_PRIPTR ""
#endif

#define PRId8   "d"
#define PRId16  "d"
#define PRId32  "d"
#define PRId64  WRP_PRI64 "d"
#define PRIi8   "i"
#define PRIi16  "i"
#define PRIi32  "i"
#define PRIi64  WRP_PRI64 "i"
#define PRIu8   "u"
#define PRIu16  "u"
#define PRIu32  "u"
#define PRIu64  WRP_PRI64 "u"
#define PRIo8   "o"
#define PRIo16  "o"
#define PRIo32  "o"
#define PRIo64  WRP_PRI64 "o"
#define PRIx8   "x"
#define PRIx16  "x"
#define PRIx32  "x"
#define PRIx64  WRP_PRI64 "x"
#define PRIX8   "X"
#define PRIX16  "X"
#define PRIX32  "X"
#define PRIX64  WRP_PRI64 "X"
#define PRIdMAX WRP_PRI64 "d"
#define PRIiMAX WRP_PRI64 "i"
#define PRIuMAX WRP_PRI64 "u"
#define PRIxMAX WRP_PRI64 "x"
#define PRIXMAX WRP_PRI64 "X"
#define PRIdPTR WRP_PRIPTR "d"
#define PRIiPTR WRP_PRIPTR "i"
#define PRIuPTR WRP_PRIPTR "u"
#define PRIxPTR WRP_PRIPTR "x"
#define PRIXPTR WRP_PRIPTR "X"

#define SCNd32  "d"
#define SCNi32  "i"
#define SCNu32  "u"
#define SCNx32  "x"
#define SCNd64  WRP_PRI64 "d"
#define SCNi64  WRP_PRI64 "i"
#define SCNu64  WRP_PRI64 "u"
#define SCNx64  WRP_PRI64 "x"
#define SCNdMAX WRP_PRI64 "d"
#define SCNuMAX WRP_PRI64 "u"

typedef struct { intmax_t quot, rem; } imaxdiv_t;

intmax_t imaxabs(intmax_t j);
imaxdiv_t imaxdiv(intmax_t numer, intmax_t denom);
intmax_t strtoimax(const char *s, char **end, int base);
uintmax_t strtoumax(const char *s, char **end, int base);

#ifdef __cplusplus
}
#endif

#endif
