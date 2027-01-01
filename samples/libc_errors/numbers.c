/* SPDX-License-Identifier: GPL-3.0-or-later */
/* numbers.c - the errors of <stdlib.h>, <inttypes.h>, <time.h>, <string.h>
 * and <math.h>. */
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <locale.h>
#include <fenv.h>
#include <math.h>
#include <stdarg.h>
#include <string.h>
#include <time.h>
#include "libc_errors.h"

#define MANY "99999999999999999999999"

static void memory(void)
{
    /* Not seen through by the compiler. */
    volatile size_t most = SIZE_MAX;
    char *kept = malloc(100), *p;
    strcpy(kept, "kept");
    E(malloc, ENOMEM, "more than there is", !(p = malloc(most / 2)));
    E(malloc, ENOMEM, "all that a size_t can count", !(p = malloc(most)));
    E(calloc, ENOMEM, "a product no size_t can hold", !(p = calloc(most / 2, 3)));
    E(realloc, ENOMEM, "more than there is", !(p = realloc(kept, most / 2)) && strcmp(kept, "kept") == 0);
    E(aligned_alloc, ENOMEM, "more than there is", !(p = aligned_alloc(16, most / 2)));
    E(aligned_alloc, EINVAL, "an alignment of 3", !(p = aligned_alloc(3, 3)));
    E(aligned_alloc, EINVAL, "an alignment of 32", !(p = aligned_alloc(32, 32)));
    free(kept);

    /* A string that no free block can hold again. */
    size_t length = 300000;
    char *s = malloc(length + 1);
    void **blocks = NULL;
    memset(s, 's', length);
    s[length] = '\0';
    for (size_t size = most / 4; size > length; size = size / 2 > length || size == length + 1 ? size / 2 : length + 1)
        for (void **b; (b = malloc(size)) != NULL; blocks = b) *b = blocks;
    E(strdup, ENOMEM, "no memory is left", !(p = strdup(s)));
    while (blocks) { void **next = *blocks; free(blocks); blocks = next; }
    free(s);
}

static int vss(const char *s, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vsscanf(s, fmt, ap); va_end(ap); return n; }

static void parsing(void)
{
    char *end;
    E(strtol, EINVAL, "base 37", strtol("1", &end, 37) == 0);
    E(strtol, ERANGE, "too large", strtol(MANY, &end, 10) == LONG_MAX && *end == '\0');
    E(strtoll, EINVAL, "base 1", strtoll("1", &end, 1) == 0);
    E(strtoll, ERANGE, "too small", strtoll("-" MANY, &end, 10) == LLONG_MIN);
    E(strtoimax, EINVAL, "base -2", strtoimax("1", &end, -2) == 0);
    E(strtoimax, ERANGE, "too large", strtoimax(MANY, &end, 10) == INTMAX_MAX);
    E(strtoul, EINVAL, "base 37", strtoul("1", &end, 37) == 0);
    E(strtoul, ERANGE, "too large", strtoul(MANY, &end, 10) == ULONG_MAX);
    E(strtoull, EINVAL, "base 37", strtoull("1", &end, 37) == 0);
    E(strtoull, ERANGE, "too large", strtoull(MANY, &end, 10) == ULLONG_MAX);
    E(strtoumax, EINVAL, "base 37", strtoumax("1", &end, 37) == 0);
    E(strtoumax, ERANGE, "too large", strtoumax(MANY, &end, 10) == UINTMAX_MAX);
    E(strtod, ERANGE, "too large", strtod("1e400", &end) == HUGE_VAL);
    E(strtod, ERANGE, "too small", strtod("1e-400", &end) == 0);
    E(strtod, ERANGE, "too small for all its digits", strtod("1.23456789012345678e-310", &end) > 0);
    E(strtof, ERANGE, "too large", isinf(strtof("1e39", &end)));
    E(strtold, ERANGE, "too large", isinf(strtold("-1e5000", &end)));
    long long wide;
    E(sscanf, ERANGE, "too large", sscanf(MANY, "%lld", &wide) == 1 && wide == LLONG_MAX);
    E(vsscanf, ERANGE, "too large", vss(MANY, "%lld", &wide) == 1 && wide == LLONG_MAX);
    E(atoi, ERANGE, "too large", atoi(MANY) == (int)LONG_MAX);
    E(atol, ERANGE, "too large", atol(MANY) == LONG_MAX);
    E(atoll, ERANGE, "too large", atoll(MANY) == LLONG_MAX);
    E(atof, ERANGE, "too large", atof("1e400") == HUGE_VAL);
    holds("a number without digits leaves errno", (errno = 0, strtol("x", &end, 10) == 0 && errno == 0 && *end == 'x'));
}

static void calendar(void)
{
    char buf[8];
    time_t far = LLONG_MAX / 2, farthest = LLONG_MAX;
    struct tm tm = { .tm_year = INT_MAX, .tm_mon = 12, .tm_mday = 1 }, out;
    struct timespec ts;
    E(gmtime, EOVERFLOW, "a year no int can hold", !gmtime(&far));
    E(gmtime_r, EOVERFLOW, "a year no int can hold", !gmtime_r(&far, &out));
    E(localtime, EOVERFLOW, "a year no int can hold", !localtime(&farthest));
    E(localtime_r, EOVERFLOW, "a year no int can hold", !localtime_r(&far, &out));
    E(ctime, EOVERFLOW, "a year no int can hold", !ctime(&far));
    E(mktime, EOVERFLOW, "a year no int can hold", mktime(&tm) == -1 && tm.tm_mon == 12);
    time_t now = 0;
    E(strftime, ERANGE, "a buffer of 8 bytes", strftime(buf, sizeof buf, "%Y-%m-%d", gmtime(&now)) == 0);
    holds("timespec_get without TIME_UTC", timespec_get(&ts, TIME_UTC + 1) == 0);
    holds("no such locale", setlocale(LC_ALL, "xx-none") == NULL && setlocale(99, "C") == NULL);
    holds("no such rounding", fesetround(1) != 0);
}

/* What system() leaves in another one of this program, with `env`. */
static int shell_error(char *env)
{
    static char args[] = "LIBC_ERRORS\0no-shell\0";
    char self[CCHMAXPATH], why[100];
    PPIB pib;
    PTIB tib;
    RESULTCODES result = { 0, 0 };
    DosGetInfoBlocks(&tib, &pib);
    DosQueryModuleName(pib->pib_hmte, sizeof self, self);
    APIRET rc = DosExecPgm(why, sizeof why, EXEC_SYNC, args, env, &result, self);
    holds("another one of this program", rc == NO_ERROR && result.codeResult >= 100);
    return (int)result.codeResult - 100;
}

static void programs(void)
{
    static char none[] = "COMSPEC=C:\\NOSHELL.EXE\0", text[] = "COMSPEC=" TEXT_FILE "\0";
    E(system, ENOENT, "no command processor", (errno = shell_error(none), 1));
    E(system, ENOEXEC, "a text as the command processor", (errno = shell_error(text), 1));
}

/* A function for double, float and long double, each with its own line. */
#define E3(function, error, when, test, ...) \
    do { \
        NAMED(#function, #error, error, when, test(function(__VA_ARGS__))); \
        NAMED(#function "f", #error, error, when, test(function##f(__VA_ARGS__))); \
        NAMED(#function "l", #error, error, when, test(function##l(__VA_ARGS__))); \
    } while (0)
#define is_zero(x) ((x) == 0)
#define is_any(x)  ((void)(x), 1)
/* The largest of each type. */
#define E3MAX(function, when, ...) \
    do { \
        NAMED(#function, "ERANGE", ERANGE, when, isinf(function(DBL_MAX, ##__VA_ARGS__))); \
        NAMED(#function "f", "ERANGE", ERANGE, when, isinf(function##f(FLT_MAX, ##__VA_ARGS__))); \
        NAMED(#function "l", "ERANGE", ERANGE, when, isinf(function##l(LDBL_MAX, ##__VA_ARGS__))); \
    } while (0)

static void domains(void)
{
    const double inf = INFINITY;
    int i;
    E3(sqrt, EDOM, "-1", isnan, -1);
    E3(fmod, EDOM, "by 0", isnan, 1, 0);
    E3(remainder, EDOM, "of an infinity", isnan, inf, 1);
    E3(remquo, EDOM, "by 0", isnan, 1, 0, &i);
    E3(log, EDOM, "-1", isnan, -1);
    E3(log2, EDOM, "-1", isnan, -1);
    E3(log10, EDOM, "-1", isnan, -1);
    E3(log1p, EDOM, "-2", isnan, -2);
    E3(pow, EDOM, "-8 to a third", isnan, -8, 1.0 / 3);
    E3(sin, EDOM, "an infinity", isnan, inf);
    E3(cos, EDOM, "an infinity", isnan, -inf);
    E3(tan, EDOM, "an infinity", isnan, inf);
    E3(asin, EDOM, "2", isnan, 2);
    E3(acos, EDOM, "-2", isnan, -2);
    E3(acosh, EDOM, "0", isnan, 0);
    E3(atanh, EDOM, "2", isnan, 2);
    E3(fma, EDOM, "an infinity times 0", isnan, inf, 0, 1);
    E3(fma, EDOM, "an infinity less another", isnan, inf, 1, -inf);
    E3(tgamma, EDOM, "-3", isnan, -3);
    E3(ilogb, EDOM, "0", is_any, 0);
    E3(ilogb, EDOM, "a NaN", is_any, NAN);
    E3(lrint, EDOM, "1e30", LONG_MAX ==, 1e30);
    E3(llrint, EDOM, "-1e30", LLONG_MIN ==, -1e30);
    E3(lround, EDOM, "a NaN", is_any, NAN);
    E3(llround, EDOM, "an infinity", LLONG_MAX ==, inf);
}

static void ranges(void)
{
    E3(ldexp, ERANGE, "too large", isinf, 1, 20000);
    E3(ldexp, ERANGE, "too small", is_zero, 1, -20000);
    E3(scalbn, ERANGE, "too large", isinf, -1, 20000);
    E3(scalbln, ERANGE, "too small", is_zero, 1, -20000);
    E3(exp, ERANGE, "too large", isinf, 12000);
    E3(exp, ERANGE, "too small", is_zero, -12000);
    E(exp, ERANGE, "just too large", isinf(exp(709.9)));
    E3(exp2, ERANGE, "too large", isinf, 16384);
    E3(exp2, ERANGE, "too small", is_zero, -17000);
    E3(expm1, ERANGE, "too large", isinf, 12000);
    E3(cosh, ERANGE, "too large", isinf, -12000);
    E3(sinh, ERANGE, "too large", isinf, 12000);
    E(hypot, ERANGE, "too large", isinf(hypot(DBL_MAX, DBL_MAX)));
    E(hypotf, ERANGE, "too large", isinf(hypotf(FLT_MAX, FLT_MAX)));
    E(hypotl, ERANGE, "too large", isinf(hypotl(LDBL_MAX, LDBL_MAX)));
    E3(log, ERANGE, "0", isinf, 0);
    E3(log2, ERANGE, "0", isinf, 0);
    E3(log10, ERANGE, "0", isinf, 0);
    E3(log1p, ERANGE, "-1", isinf, -1);
    E3(logb, ERANGE, "0", isinf, 0);
    E3(pow, ERANGE, "too large", isinf, 10, 6000);
    E3(pow, ERANGE, "too small", is_zero, 10, -6000);
    E3(pow, ERANGE, "0 to the -1", isinf, 0, -1);
    E3(atanh, ERANGE, "1", isinf, 1);
    E3MAX(fma, "too large", 2, 0);
    E3MAX(nextafter, "the largest and up", INFINITY);
    E3MAX(nexttoward, "the largest and up", INFINITY);
    E3(nextafter, ERANGE, "0 and up", is_any, 0, 1);
    E3(erfc, ERANGE, "too small", is_zero, 200);
    E3(lgamma, ERANGE, "-2", isinf, -2);
    E3MAX(lgamma, "too large");
    E3(tgamma, ERANGE, "0", isinf, 0);
    E3(tgamma, ERANGE, "too large", isinf, 2000);
    E3(tgamma, ERANGE, "too small", is_zero, -2000.5);
    E(fdim, ERANGE, "too large", isinf(fdim(DBL_MAX, -DBL_MAX)));
    E(fdimf, ERANGE, "too large", isinf(fdimf(FLT_MAX, -FLT_MAX)));
    E(fdiml, ERANGE, "too large", isinf(fdiml(LDBL_MAX, -LDBL_MAX)));
}

/* What is no error leaves errno as it was. */
static void no_errors(void)
{
    const double inf = INFINITY;
    errno = 0;
    holds("exp of an infinity", exp(inf) == inf && exp(-inf) == 0 && errno == 0);
    holds("pow of a negative infinity to a broken power", pow(-inf, 0.5) == inf && pow(-inf, -0.5) == 0 && !signbit(pow(-inf, -0.5)) && errno == 0);
    holds("pow of an infinity", pow(inf, 2) == inf && pow(-inf, 3) == -inf && pow(inf, -2) == 0 && errno == 0);
    holds("sinh and cosh of an infinity", sinh(-inf) == -inf && cosh(-inf) == inf && errno == 0);
    holds("expm1 far below 0", expm1(-1e9) == -1 && expm1l(-1e9) == -1 && errno == 0);
    holds("hypot of an infinity", hypot(inf, 1) == inf && hypotl(inf, 1) == inf && errno == 0);
    holds("tgamma of an infinity", tgamma(inf) == inf && errno == 0);
    holds("atan2f of an angle too small", atan2f(1e-30f, 1e30f) == 0 && errno == 0);
    holds("strtod of a small number whose digits all fit", strtod("0x1p-1070", NULL) == 0x1p-1070 && errno == 0);
    holds("rounding in range", lround(-2.5) == -3 && llrint(0x1p62) == 1LL << 62 && errno == 0);
    holds("sinh and cosh", fabs(sinh(1) - 1.1752011936438014) < 1e-15 && fabs(cosh(1) - 1.5430806348152437) < 1e-15 && errno == 0);
}

void numbers(void)
{
    memory();
    parsing();
    calendar();
    programs();
    domains();
    ranges();
    no_errors();
}
