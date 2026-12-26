/* SPDX-License-Identifier: GPL-3.0-or-later */
/* c_locale_test - <locale.h> of Warpine's C library (ADR-0235), built by
 * GCC or clang for both kinds of programs: the user's own locales, and
 * Chinese, Japanese and German by their names. Run it with a UTF-8 code
 * page, in the locales of a reader of Chinese who lives in Japan:
 *   warpine --language=zh_TW --country=JP --codepage=1208 c_locale_test.exe
 * Every check prints ok or FAIL. */
#include <locale.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unidef.h>

static int passed, checks;

static void check(int ok, const char *what)
{
    checks++;
    passed += ok != 0;
    printf("c_locale_test: %s: %s\n", what, ok ? "ok" : "FAIL");
}

/* 2026-01-05 09:07:03, a Monday. */
static const struct tm monday = { 3, 7, 9, 5, 0, 126, 1, 4, 0 };

static int written(const char *format, const struct tm *when, const char *want)
{
    char out[128];
    size_t n = strftime(out, sizeof out, format, when);
    if (n == strlen(want) && !strcmp(out, want)) return 1;
    printf("  %s gives [%s]\n", format, n ? out : "");
    return 0;
}

static int printed(double v, const char *format, const char *want)
{
    char out[64];
    snprintf(out, sizeof out, format, v);
    return !strcmp(out, want);
}

static void c_locale(void)
{
    static const struct tm new_year = { 0, 0, 0, 1, 0, 127, 5, 0, 0 };
    const struct lconv *c = localeconv();
    char zone[8];

    check(!strcmp(setlocale(LC_ALL, NULL), "C") && !strcmp(setlocale(LC_TIME, NULL), "C"), "a program begins in the C locale");
    check(!strcmp(c->decimal_point, ".") && !*c->thousands_sep && !*c->currency_symbol && c->frac_digits == CHAR_MAX && c->int_n_sign_posn == CHAR_MAX, "its conventions");
    check(written("%c|%x|%X", &monday, "Mon Jan  5 09:07:03 2026|01/05/26|09:07:03"), "its dates");
    check(written("%C %D %e %F %h %I %j %n%t%% %r %R %T %u", &monday, "20 01/05/26  5 2026-01-05 Jan 09 005 \n\t% 09:07:03 AM 09:07 09:07:03 1"), "every conversion of C99");
    check(written("%G-W%V %g %U %W %y|%Ey %Od", &new_year, "2026-W53 26 00 00 27|27 01"), "the weeks of ISO 8601");
    check(strftime(zone, sizeof zone, "%z", &monday) == 5 && (zone[0] == '+' || zone[0] == '-'), "the zone");
    check(strftime(zone, 4, "%Y", &monday) == 0 && strftime(zone, 5, "%Y", &monday) == 4, "into too little room");
}

static void the_users(void)
{
    char *all = setlocale(LC_ALL, ""), *again;
    const struct lconv *c;

    printf("c_locale_test: the user's: %s\n", all ? all : "none");
    check(all && !strcmp(all, "zh_TW zh_TW ja_JP ja_JP ja_JP zh_TW"), "the user's six locales");
    check(!strcmp(setlocale(LC_TIME, NULL), "ja_JP") && !strcmp(setlocale(LC_MESSAGES, NULL), "zh_TW"), "each by its name");
    check(written("%c %A", &monday, "2026年01月05日 09:07:03 月曜日"), "dates in Japanese");
    check(strcoll("一", "大") < 0 && strcoll("大", "北") < 0, "order by the strokes of Chinese");
    c = localeconv();
    check(!strcmp(c->currency_symbol, "¥") && !strcmp(c->int_curr_symbol, "JPY ") && c->frac_digits == 0 && c->p_cs_precedes == 1 && !strcmp(c->mon_thousands_sep, ","), "money in yen");
    again = all ? strdup(all) : NULL;
    check(again && setlocale(LC_ALL, "C") && !strcmp(setlocale(LC_ALL, NULL), "C") && setlocale(LC_ALL, again) && !strcmp(setlocale(LC_ALL, NULL), again), "what setlocale gave makes it again");
    free(again);
}

static void german(void)
{
    char x[64], y[64], *end;
    double d = 0;
    const struct lconv *c;
    size_t n;

    check(setlocale(LC_ALL, "de_DE.UTF-8") && !strcmp(setlocale(LC_ALL, NULL), "de_DE"), "one name for all");
    check(written("%A, %d. %B %Y, %X", &monday, "Montag, 05. Januar 2026, 09:07:03"), "dates in German");
    check(printed(1234.5, "%.2f", "1234,50") && printed(0.00125, "%e", "1,250000e-03") && printed(0.25, "%g", "0,25") && printed(1.5, "%a", "0x1,8p+0"), "numbers with a comma");
    d = strtod("1,5x", &end);
    check(d == 1.5 && *end == 'x' && strtod("1.5", NULL) == 1.0 && sscanf("2,75", "%lf", &d) == 1 && d == 2.75, "and read so");
    c = localeconv();
    check(!strcmp(c->decimal_point, ",") && !strcmp(c->thousands_sep, ".") && !strcmp(c->grouping, "\3") && !strcmp(c->currency_symbol, "€") && c->p_cs_precedes == 0
          && c->p_sep_by_space == 1 && !strcmp(c->negative_sign, "-"), "its conventions in German");
    n = strxfrm(NULL, "Äpfel", 0);
    check(n && strxfrm(x, "Äpfel", sizeof x) == n && strlen(x) == n && strxfrm(y, "Birne", sizeof y) && strcmp(x, y) < 0 && strcoll("Äpfel", "Birne") < 0, "Ä is before B");
    check(strftime(x, 7, "%Y年", &monday) == 0 && strftime(x, 8, "%Y年", &monday) == 7, "bytes are counted, not characters");
    check(strftime(x, 64, "%z|%%z", &monday) == 8 && !strcmp(x + 5, "|%z") && strftime(x, 64, "", &monday) == 0, "the zone in a locale too");

    check(!setlocale(LC_ALL, "xx_XX") && !setlocale(LC_ALL, "no such locale") && !setlocale(99, "C") && !strcmp(setlocale(LC_ALL, NULL), "de_DE"), "a name that is none changes nothing");
    check(setlocale(LC_NUMERIC, "C") && printed(0.5, "%.1f", "0.5") && !strcmp(setlocale(LC_ALL, NULL), "de_DE de_DE C de_DE de_DE de_DE") && written("%B", &monday, "Januar"), "one category back in C");
    check(!strcmp(localeconv()->decimal_point, ".") && !strcmp(localeconv()->mon_decimal_point, ","), "with its sign alone");
    check(setlocale(LC_ALL, "POSIX") && !strcmp(setlocale(LC_ALL, NULL), "C") && written("%A", &monday, "Monday") && strcoll("Ä", "B") > 0, "and all of it");
}

int main(void)
{
    c_locale();
    the_users();
    german();
    printf("c_locale_test: done %d/%d\n", passed, checks);
    return passed == checks ? 0 : 1;
}
