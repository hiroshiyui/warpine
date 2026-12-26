/* SPDX-License-Identifier: GPL-3.0-or-later */
/* locale.h - Warpine's small C runtime (ADR-0235): the user's locales, by
 * LIBUNI. A program begins in the C locale. setlocale(LC_ALL, "") takes the
 * user's, each category on its own; a name is one like "ja_JP", or six of
 * them in the order of the categories below, as setlocale gives them back.
 *
 * What follows the locale: strftime (LC_TIME); the decimal sign of printf,
 * scanf and strtod (LC_NUMERIC); strcoll and strxfrm (LC_COLLATE);
 * localeconv. <ctype.h> and the multibyte functions stay the C locale's.
 * Texts are in the code page the process had at the last setlocale. A
 * program and each of its DLLs with a C runtime have their own locale. */
#ifndef WARPINE_LOCALE_H
#define WARPINE_LOCALE_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* LIBUNI's numbers, as <unidef.h> has them too. */
#undef LC_ALL
#undef LC_COLLATE
#undef LC_CTYPE
#undef LC_NUMERIC
#undef LC_MONETARY
#undef LC_TIME
#undef LC_MESSAGES
#define LC_ALL          (-1)
#define LC_COLLATE      0
#define LC_CTYPE        1
#define LC_NUMERIC      2
#define LC_MONETARY     3
#define LC_TIME         4
#define LC_MESSAGES     5

/* C99 7.11. A number that is CHAR_MAX is not known. */
struct lconv {
    char *decimal_point;
    char *thousands_sep;
    char *grouping;
    char *int_curr_symbol;
    char *currency_symbol;
    char *mon_decimal_point;
    char *mon_thousands_sep;
    char *mon_grouping;
    char *positive_sign;
    char *negative_sign;
    char  int_frac_digits;
    char  frac_digits;
    char  p_cs_precedes;
    char  p_sep_by_space;
    char  n_cs_precedes;
    char  n_sep_by_space;
    char  p_sign_posn;
    char  n_sign_posn;
    char  int_p_cs_precedes;
    char  int_p_sep_by_space;
    char  int_n_cs_precedes;
    char  int_n_sep_by_space;
    char  int_p_sign_posn;
    char  int_n_sign_posn;
};

char         *setlocale(int category, const char *name);
struct lconv *localeconv(void);

#ifdef __cplusplus
}
#endif

#endif
