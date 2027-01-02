/* SPDX-License-Identifier: GPL-3.0-or-later */
/* c_sdk_test.c - Warpine's SDK for GCC and clang (ADR-0096): os2.h, the
 * Pascal-order VIO calls and the small C runtime, from a program built by
 * an unmodified compiler. Run as `c_sdk_test alpha "beta gamma"`; prints
 * one ok / FAIL line per check and "c_sdk_test: done N/M". */
#define INCL_BASE
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <math.h>
#include <inttypes.h>
#include <wchar.h>
#include <fenv.h>
#include <time.h>

static int passed, total;

static void check(int ok, const char *what)
{
    total++;
    if (ok) passed++;
    printf("%s %s\n", ok ? "ok" : "FAIL", what);
}

/* ── The headers ────────────────────────────────────────────────────── */
_Static_assert(sizeof(FILESTATUS3) == 24, "FILESTATUS3");
_Static_assert(offsetof(FILEFINDBUF3, cchName) == 28, "FILEFINDBUF3.cchName");
_Static_assert(offsetof(FILEFINDBUF3, achName) == 29, "FILEFINDBUF3.achName");
_Static_assert(sizeof(DATETIME) == 12, "DATETIME");
_Static_assert(sizeof(KBDKEYINFO) == 10, "KBDKEYINFO");
_Static_assert(sizeof(MOUEVENTINFO) == 10, "MOUEVENTINFO");
_Static_assert(offsetof(VIOMODEINFO, buf_addr) == 14, "VIOMODEINFO.buf_addr");
_Static_assert(offsetof(CONTEXTRECORD, ctx_SegGs) == 0x70, "CONTEXTRECORD.ctx_SegGs");
_Static_assert(offsetof(CONTEXTRECORD, ctx_RegEip) == 0x9C, "CONTEXTRECORD.ctx_RegEip");
_Static_assert(sizeof(CONTEXTRECORD) == 0xB0, "CONTEXTRECORD");
_Static_assert(sizeof(FILEFINDBUF3) == 288 && sizeof(FEA2) == 12, "padded to 4 bytes");
_Static_assert(offsetof(PIB, pib_pchcmd) == 0x0C, "PIB.pib_pchcmd");
_Static_assert(offsetof(FEA2, szName) == 8 && offsetof(FEA2, cbValue) == 6, "FEA2");
_Static_assert(offsetof(GEA2, szName) == 5, "GEA2");
_Static_assert(sizeof(EAOP2) == 12 && offsetof(EAOP2, oError) == 8, "EAOP2");

/* ── Start-up: arguments and environment ────────────────────────────── */
static void test_startup(int argc, char **argv, char **envp)
{
    check(argc == 3, "argc counts the program and two arguments");
    check(argc == 3 && !strcmp(argv[1], "alpha"), "argv[1] is alpha");
    check(argc == 3 && !strcmp(argv[2], "beta gamma"), "a quoted argument stays one");
    check(argv[argc] == NULL, "argv ends with NULL");
    const char *os = getenv("OS");
    check(os && !strcmp(os, "OS2"), "getenv finds OS=OS2");
    check(getenv("WARPINE_NO_SUCH_VARIABLE") == NULL, "getenv of an unset name is NULL");
    int found = 0;
    for (char **e = envp; e && *e; e++) found |= !strcmp(*e, "OS=OS2");
    check(found, "envp holds OS=OS2");
    PTIB tib;
    PPIB pib;
    check(DosGetInfoBlocks(&tib, &pib) == NO_ERROR && pib->pib_pchcmd == argv[0],
          "argv[0] is the PIB's command line");
}

/* ── Strings and formatting ─────────────────────────────────────────── */
static void test_strings(void)
{
    char buf[64];
    check(strlen("warpine") == 7 && !strcmp("abc", "abc") && strcmp("abc", "abd") < 0,
          "strlen and strcmp");
    check(!stricmp("OS/2 Warp", "os/2 WARP") && strncmp("abcdef", "abcxyz", 3) == 0,
          "stricmp and strncmp");
    strcpy(buf, "Hello");
    strcat(buf, ", world");
    check(!strcmp(buf, "Hello, world") && strchr(buf, ',') == buf + 5 && strrchr(buf, 'o') == buf + 8,
          "strcpy, strcat, strchr, strrchr");
    check(strstr(buf, "world") == buf + 7 && strstr(buf, "warp") == NULL, "strstr");
    memmove(buf + 2, buf, 5);
    check(!memcmp(buf, "HeHello", 7), "memmove with overlap");
    char tok[] = "a,b;;c";
    char *save, *t1 = strtok_r(tok, ",;", &save), *t2 = strtok_r(NULL, ",;", &save),
         *t3 = strtok_r(NULL, ",;", &save), *t4 = strtok_r(NULL, ",;", &save);
    check(t1 && t2 && t3 && !t4 && !strcmp(t1, "a") && !strcmp(t2, "b") && !strcmp(t3, "c"),
          "strtok_r");

    snprintf(buf, sizeof buf, "[%5d|%-5d|%05d|%+d|%x|%#X|%o]", 42, 42, 42, 42, 255, 255, 8);
    check(!strcmp(buf, "[   42|42   |00042|+42|ff|0XFF|10]"), "printf integers, flags, widths");
    snprintf(buf, sizeof buf, "[%s|%.3s|%8s|%-4c|%%|%u]", "os2", "warpine", "right", 'x', 4000000000u);
    check(!strcmp(buf, "[os2|war|   right|x   |%|4000000000]"), "printf strings, chars, unsigned");
    snprintf(buf, sizeof buf, "%lld %llu %lld", -9000000000LL, 18446744073709551615ULL, LLONG_MIN);
    check(!strcmp(buf, "-9000000000 18446744073709551615 -9223372036854775808"), "printf long long");
    int n = snprintf(buf, 6, "%s", "truncated");
    check(n == 9 && !strcmp(buf, "trunc"), "snprintf truncates and counts");
    snprintf(buf, sizeof buf, "%*d|%.*d", 4, 7, 3, 7);
    check(!strcmp(buf, "   7|007"), "printf * width and precision");
}

/* ── Floating point in printf ───────────────────────────────────────── */
/* The expected text is what a correctly rounding printf prints (ties to
 * even on the exact binary value). */
static void test_floats(void)
{
    static const struct { const char *fmt; double value; const char *want; } cases[] = {
        { "%f", 3.14159, "3.141590" },
        { "%.2f", 2.675, "2.67" },
        { "%.0f", 0.5, "0" },
        { "%.0f", 1.5, "2" },
        { "%.0f", 2.5, "2" },
        { "%e", 1234.5, "1.234500e+03" },
        { "%.3e", 5e-324, "4.941e-324" },
        { "%g", 0.0001234, "0.0001234" },
        { "%g", 1e+20, "1e+20" },
        { "%g", 100000.0, "100000" },
        { "%g", 1000000.0, "1e+06" },
        { "%.17g", 0.1, "0.10000000000000001" },
        { "%.20f", 0.1, "0.10000000000000000555" },
        { "%10.3f", -1.5, "    -1.500" },
        { "%+.1e", 0.0, "+0.0e+00" },
        { "%#.3g", 1.0, "1.00" },
        { "%.3g", 100.0, "100" },
        { "%G", 1e-10, "1E-10" },
        { "%05.1f", 2.25, "002.2" },
        { "%-8.2e|", -0.000123456, "-1.23e-04|" },
        { "%.15g", 1152921504606846976.0, "1.15292150460685e+18" },
        { "%f", 1e+300, "1000000000000000052504760255204420248704468581108159154915854115511802457988908195786371375080447864043704443832883878176942523235360430575644792184786706982848387200926575803737830233794788090059368953234970799945081119038967640880074652742780142494579258788820056842838115669472196386865459400540160.000000" },
        { "%.10g", 1.0 / 3.0, "0.3333333333" },
        { "%g", 123456789.0, "1.23457e+08" },
        { "%.0e", 15.0, "2e+01" },
        { "%.1f", 0.05, "0.1" },
        { "%#.0f", 3.0, "3." },
        { "%g", 1e-05, "1e-05" },
        { "% .3f", 1.0005, " 1.000" },
    };
    int good = 0, n = (int)(sizeof cases / sizeof cases[0]);
    char buf[400];
    for (int i = 0; i < n; i++) {
        snprintf(buf, sizeof buf, cases[i].fmt, cases[i].value);
        if (!strcmp(buf, cases[i].want)) good++;
        else printf("  %s of %.17g: got \"%s\" want \"%s\"\n", cases[i].fmt, cases[i].value, buf, cases[i].want);
    }
    check(good == n, "printf %f / %e / %g round the exact binary value, ties to even");
    double inf = __builtin_inf(), nan = __builtin_nan("");
    snprintf(buf, sizeof buf, "%f %E %5.1f %g", inf, -inf, nan, -0.0);
    check(!strcmp(buf, "inf -INF   nan -0"), "infinities, NaN and negative zero");
    snprintf(buf, sizeof buf, "%Lf|%.2Le", (long double)1.5, (long double)12345.0);
    check(!strcmp(buf, "1.500000|1.23e+04"), "long double arguments");
}

/* ── %a and %A (round seven D1) ─────────────────────────────────────── */
/* The expected text is glibc's: normalized, a subnormal 0x0.…p-1022, the
 * fraction's shortest exact digits without a precision, rounded to nearest
 * even with one (a carry giving 0x2). */
static void test_hex_floats(void)
{
    static const struct { const char *fmt; double value; const char *want; } cases[] = {
        { "%a", 0x1p+0, "0x1p+0" },
        { "%a", 0x1.999999999999ap-4, "0x1.999999999999ap-4" },
        { "%A", -0x1.999999999999ap-4, "-0X1.999999999999AP-4" },
        { "%a", 0x0p+0, "0x0p+0" },
        { "%a", -0x0p+0, "-0x0p+0" },
        { "%a", 0x0.0000000000001p-1022, "0x0.0000000000001p-1022" },
        { "%a", 0x1p-1022, "0x1p-1022" },
        { "%a", 0x1.fffffffffffffp+1023, "0x1.fffffffffffffp+1023" },
        { "%.0a", 0x1.8p+0, "0x2p+0" },
        { "%.0a", 0x1.4p+1, "0x1p+1" },
        { "%.1a", 0x1.5555555555555p-2, "0x1.5p-2" },
        { "%.3a", 0x1p+0, "0x1.000p+0" },
        { "%#a", 0x1p+0, "0x1.p+0" },
        { "%#.0a", 0x1p+0, "0x1.p+0" },
        { "%.2a", 0x1.ff8p+0, "0x2.00p+0" },
        { "%+a", 0x1.8p+1, "+0x1.8p+1" },
        { "% a", 0x1p-1, " 0x1p-1" },
        { "%012a", 0x1.8p+0, "0x00001.8p+0" },
        { "%-12a|", 0x1.8p+0, "0x1.8p+0    |" },
        { "%15.20a", 0x1.234p-4, "0x1.23400000000000000000p-4" },
        { "%.13a", 0x1.999999999999ap-4, "0x1.999999999999ap-4" },
        { "%.12a", 0x1.999999999999ap-4, "0x1.99999999999ap-4" },
        { "%a", 0x1.7e43c8800759cp+996, "0x1.7e43c8800759cp+996" },
        { "%.1a", 0x1.08p+0, "0x1.0p+0" },
        { "%.1a", 0x1.18p+0, "0x1.2p+0" },
    };
    int good = 0, n = (int)(sizeof cases / sizeof cases[0]);
    char buf[64];
    for (int i = 0; i < n; i++) {
        snprintf(buf, sizeof buf, cases[i].fmt, cases[i].value);
        if (!strcmp(buf, cases[i].want)) good++;
        else printf("  %s: got \"%s\" want \"%s\"\n", cases[i].fmt, buf, cases[i].want);
    }
    check(good == n, "printf %a / %A: hexadecimal, exact or rounded to nearest even");
    snprintf(buf, sizeof buf, "%a %A %La", __builtin_inf(), -__builtin_inf(), (long double)0.5);
    check(!strcmp(buf, "inf -INF 0x1p-1"), "%a of infinities and a long double");
}

/* ── strtod and <math.h> ────────────────────────────────────────────── */
static uint64_t bits(double d) { uint64_t b; memcpy(&b, &d, sizeof b); return b; }

/* Every expected value is what a correctly rounding strtod gives (taken
 * from Python's float()). */
static void test_strtod(void)
{
    static const struct { const char *text; uint64_t want; } cases[] = {
        { "0.1", 0x3FB999999999999AULL },
        { "1e23", 0x44B52D02C7E14AF6ULL },
        { "2.2250738585072011e-308", 0x000FFFFFFFFFFFFFULL },
        { "2.2250738585072012e-308", 0x0010000000000000ULL },
        { "4.9e-324", 0x0000000000000001ULL },
        { "2.4703282292062327e-324", 0x0000000000000000ULL },
        { "2.4703282292062328e-324", 0x0000000000000001ULL },
        { "1.7976931348623157e308", 0x7FEFFFFFFFFFFFFFULL },
        { "1.7976931348623158e308", 0x7FEFFFFFFFFFFFFFULL },
        { "1.7976931348623159e308", 0x7FF0000000000000ULL },
        { "0x1.8p1", 0x4008000000000000ULL },
        { "0x.8p-1074", 0x0000000000000000ULL },
        { "123456789012345678901234567890", 0x45F8EE90FF6C373EULL },
        { "3.14159265358979323846264338327950288", 0x400921FB54442D18ULL },
        { "9007199254740993", 0x4340000000000000ULL },
        { "9007199254740995", 0x4340000000000002ULL },
        { "1e-400", 0x0000000000000000ULL },
        { "0.000000000000000000000000000000000000000000001e45", 0x3FF0000000000000ULL },
        { "1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000e-100", 0x7E031CFD3999F7B0ULL },
        { "-0.0", 0x8000000000000000ULL },
        { "10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000e-400", 0x3FF0000000000000ULL },
    };
    int good = 0, n = (int)(sizeof cases / sizeof cases[0]);
    for (int i = 0; i < n; i++) {
        double v = strtod(cases[i].text, NULL);
        if (bits(v) == cases[i].want) good++;
        else printf("  strtod(%.40s): got %016llx want %016llx\n", cases[i].text,
                    (unsigned long long)bits(v), (unsigned long long)cases[i].want);
    }
    check(good == n, "strtod rounds correctly: halfway cases, subnormals, the largest double, hex");
    char *end;
    double v = strtod("  -12.5e-1xyz", &end);
    check(v == -1.25 && !strcmp(end, "xyz"), "strtod stops where the number ends");
    errno = 0;
    check(isinf(strtod("1e400", NULL)) && errno == ERANGE, "overflow is infinity with ERANGE");
    check(isinf(strtod("-Infinity", &end)) && *end == 0 && isnan(strtod("nan(x)", NULL)) && atof("2.5") == 2.5,
          "infinity, nan and atof");
    strtod("e5", &end);
    check(!strcmp(end, "e5"), "no digits: nothing read");

    /* Long inputs (code review 2026-12-03): 700 digits scaled back to
     * 0.1, and 600 digits far below 1 (a divisor of 10^930). */
    static char long_text[1100];
    char *t = long_text;
    *t++ = '1';
    for (int i = 0; i < 699; i++) *t++ = '0';
    strcpy(t, "e-700");
    int long_ok = strtod(long_text, NULL) == 0.1;
    t = long_text;
    *t++ = '0'; *t++ = '.';
    for (int i = 0; i < 330; i++) *t++ = '0';
    for (int i = 0; i < 600; i++) *t++ = '1';
    *t = 0;
    long_ok = long_ok && strtod(long_text, NULL) == strtod("1.1111111111111111111111e-331", NULL);
    check(long_ok, "strtod reads 600 and 700 digits whole");
}

/* Within one unit in the last place of the correctly rounded value. */
static int near(double got, uint64_t want)
{
    uint64_t g = bits(got);
    return (g > want ? g - want : want - g) <= 1;
}

static void test_math(void)
{
    const struct { const char *what; double got; uint64_t want; } cases[] = {
        { "sqrt(2.0)", sqrt(2.0), 0x3FF6A09E667F3BCDULL },
        { "exp(1.0)", exp(1.0), 0x4005BF0A8B145769ULL },
        { "log(10.0)", log(10.0), 0x40026BB1BBB55516ULL },
        { "log10(2.0)", log10(2.0), 0x3FD34413509F79FFULL },
        { "log2(10.0)", log2(10.0), 0x400A934F0979A371ULL },
        { "pow(2.0, 0.5)", pow(2.0, 0.5), 0x3FF6A09E667F3BCDULL },
        { "pow(10.0, -3.0)", pow(10.0, -3.0), 0x3F50624DD2F1A9FCULL },
        { "pow(-2.0, 3.0)", pow(-2.0, 3.0), 0xC020000000000000ULL },
        { "sin(1.0)", sin(1.0), 0x3FEAED548F090CEEULL },
        { "cos(1.0)", cos(1.0), 0x3FE14A280FB5068CULL },
        { "tan(0.5)", tan(0.5), 0x3FE17B4F5BF3474AULL },
        { "atan2(1.0, 1.0) * 4", atan2(1.0, 1.0) * 4, 0x400921FB54442D18ULL },
        { "asin(0.5)", asin(0.5), 0x3FE0C152382D7366ULL },
        { "acos(0.5)", acos(0.5), 0x3FF0C152382D7366ULL },
        { "atan(1e10)", atan(1e10), 0x3FF921FB543D4DE0ULL },
        { "sinh(1.0)", sinh(1.0), 0x3FF2CD9FC44EB982ULL },
        { "cosh(1.0)", cosh(1.0), 0x3FF8B07551D9F550ULL },
        { "tanh(0.5)", tanh(0.5), 0x3FDD9353D7568AF3ULL },
        { "hypot(3.0, 4.0)", hypot(3.0, 4.0), 0x4014000000000000ULL },
        { "hypot(1e300, 1e300)", hypot(1e300, 1e300), 0x7E40E4D50F99B211ULL },
        { "fmod(10.0, 3.0)", fmod(10.0, 3.0), 0x3FF0000000000000ULL },
        { "fmod(-7.5, 2.0)", fmod(-7.5, 2.0), 0xBFF8000000000000ULL },
        { "exp(-745.0)", exp(-745.0), 0x0000000000000001ULL },
    };
    int good = 0, n = (int)(sizeof cases / sizeof cases[0]);
    for (int i = 0; i < n; i++) {
        if (near(cases[i].got, cases[i].want)) good++;
        else printf("  %s: got %.17g\n", cases[i].what, cases[i].got);
    }
    check(good == n, "math functions within an ulp of the correctly rounded value");
    int e;
    double f = frexp(48.0, &e);
    check(floor(-1.5) == -2 && ceil(-1.5) == -1 && trunc(-1.5) == -1 && round(2.5) == 3 && round(-2.5) == -3
          && f == 0.75 && e == 6 && ldexp(0.75, 6) == 48, "floor, ceil, trunc, round, frexp, ldexp");
    double ip, frac = modf(-3.25, &ip);
    errno = 0;
    check(frac == -0.25 && ip == -3 && isnan(sqrt(-1)) && errno == EDOM && fabs(-0.0) == 0 && !signbit(fabs(-0.0)),
          "modf, sqrt of a negative, fabs");
    /* Code review 2026-12-04: past 2^63 the x87 leaves the argument as it
     * is, so sin(1e300) was 1e300; it is reduced first now. */
    double s = sin(1e300), c = cos(1e300), t = tan(0x1p70);
    errno = 0;
    check(fabs(s) <= 1 && fabs(c) <= 1 && fabs(s * s + c * c - 1) < 1e-9 && isfinite(t) && t != 0x1p70
          && isnan(sin(INFINITY)) && errno == EDOM,
          "sin, cos and tan past 2^63 reduced; of infinity a domain error");
}

/* ── C99's other <math.h> functions, float and long double ─────────── */

static uint32_t bitsf(float x) { uint32_t b; memcpy(&b, &x, sizeof b); return b; }

/* Within one unit in the last place of the correctly rounded float. */
static int nearf(float got, uint32_t want)
{
    uint32_t g = bitsf(got);
    return (g > want ? g - want : want - g) <= 1;
}

/* Within `tol` of `want`, relative to it. */
static int near_l(long double got, long double want, long double tol)
{
    long double d = got - want;
    if (d < 0) d = -d;
    return d <= tol * (want < 0 ? -want : want);
}

static void test_math_c99(void)
{
    const struct { const char *what; float got; uint32_t want; } fcases[] = {
        { "sqrtf(2.0f)", sqrtf(2.0f), 0x3FB504F3U },
        { "expf(1.0f)", expf(1.0f), 0x402DF854U },
        { "logf(10.0f)", logf(10.0f), 0x40135D8EU },
        { "sinf(1.0f)", sinf(1.0f), 0x3F576AA4U },
        { "cosf(1.0f)", cosf(1.0f), 0x3F0A5140U },
        { "powf(2.0f, 0.5f)", powf(2.0f, 0.5f), 0x3FB504F3U },
        { "atan2f(1.0f, 1.0f) * 4", atan2f(1.0f, 1.0f) * 4, 0x40490FDBU },
        { "tanhf(0.5f)", tanhf(0.5f), 0x3EEC9A9FU },
        { "log10f(2.0f)", log10f(2.0f), 0x3E9A209BU },
        { "asinf(0.5f)", asinf(0.5f), 0x3F060A92U },
    };
    int good = 0, n = (int)(sizeof fcases / sizeof fcases[0]);
    for (int i = 0; i < n; i++) {
        if (nearf(fcases[i].got, fcases[i].want)) good++;
        else printf("  %s: got %.9g\n", fcases[i].what, (double)fcases[i].got);
    }
    check(good == n, "float functions within an ulp of the correctly rounded value");
    errno = 0;
    float big = expf(100.0f);
    check(isinf(big) && errno == ERANGE && floorf(-2.5f) == -3 && roundf(-2.5f) == -3 && fabsf(-1.5f) == 1.5f,
          "expf overflows float with ERANGE; floorf, roundf, fabsf");

    /* long double: the x87's 64-bit mantissa, about 19 digits. */
    const long double tol = 1e-18L;
    check(near_l(sqrtl(2.0L), 1.41421356237309504880168872L, tol) && near_l(expl(1.0L), 2.71828182845904523536028747L, tol)
          && near_l(logl(10.0L), 2.30258509299404568401799145L, tol) && near_l(powl(2.0L, 0.5L), 1.41421356237309504880168872L, tol)
          && near_l(sinl(1.0L), 0.84147098480789650665250232L, tol) && near_l(cosl(1.0L), 0.54030230586813971740093660L, tol)
          && near_l(atan2l(1.0L, 1.0L) * 4, 3.14159265358979323846264338L, tol)
          && near_l(log10l(2.0L), 0.30102999566398119521373889L, tol) && near_l(cbrtl(-27.0L), -3.0L, tol),
          "long double functions to about 19 digits");
    int e;
    long double m = frexpl(48.0L, &e), ip;
    long double fr = modfl(-3.25L, &ip);
    check(floorl(-2.5L) == -3 && ceill(-2.5L) == -2 && truncl(-2.5L) == -2 && roundl(-2.5L) == -3 && rintl(-2.5L) == -2
          && m == 0.75L && e == 6 && ldexpl(0.75L, 6) == 48 && fr == -0.25L && ip == -3
          && fmodl(10.0L, 3.0L) == 1 && remainderl(11.0L, 3.0L) == -1,
          "floorl, ceill, truncl, roundl, rintl, frexpl, ldexpl, modfl, fmodl, remainderl");
    errno = 0;
    long double huge = powl(10.0L, 4000.0L);
    check(isfinite(huge) && huge > 1e3999L && errno == 0, "powl reaches long double's range (10^4000)");

    /* The rest of C99's functions, double. */
    check(copysign(3.0, -0.0) == -3 && fmin(NAN, 1.0) == 1 && fmax(2.0, NAN) == 2 && fdim(5.0, 3.0) == 2 && fdim(3.0, 5.0) == 0
          && exp2(10.0) == 1024 && cbrt(27.0) == 3 && scalbn(1.0, 10) == 1024 && ilogb(1024.0) == 10 && logb(0.25) == -2
          && lround(2.5) == 3 && lround(-2.5) == -3 && lrint(2.5) == 2 && llrint(-3.5) == -4 && remainder(10.0, 3.0) == 1,
          "copysign, fmin, fmax, fdim, exp2, cbrt, scalbn, ilogb, logb, lround, lrint, llrint, remainder");
    check(fabs(expm1(1e-10) - 1.00000000005e-10) < 1e-24 && fabs(log1p(1e-10) - 9.9999999995e-11) < 1e-24
          && fabs(asinh(1.0) - 0.88137358701954302523) < 1e-15 && fabs(acosh(2.0) - 1.31695789692481670862) < 1e-15
          && fabs(atanh(0.5) - 0.54930614433405484570) < 1e-15,
          "expm1 and log1p keep small arguments' bits; asinh, acosh, atanh");
    check(fpclassify(1e-310) == FP_SUBNORMAL && fpclassify(0.0) == FP_ZERO && fpclassify(INFINITY) == FP_INFINITE
          && isnormal(1.0) && isgreater(2.0, 1.0) && isunordered(NAN, 1.0) && !isless(NAN, 1.0),
          "fpclassify, isnormal and the comparison macros");
}

/* ── Numbers ────────────────────────────────────────────────────────── */
static int compare_ints(const void *a, const void *b)
{
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

static void test_numbers(void)
{
    char *end;
    lldiv_t q = lldiv(-7000000000LL, 3);
    check(q.quot == -2333333333LL && q.rem == -1, "lldiv truncates toward zero");
    check(strtol("  -1234xyz", &end, 10) == -1234 && *end == 'x', "strtol stops at the first non-digit");
    check(strtol("0x1F", NULL, 0) == 31 && strtol("017", NULL, 0) == 15 && strtoul("z", NULL, 36) == 35,
          "strtol bases 0 and 36");
    errno = 0;
    check(strtol("99999999999", NULL, 10) == LONG_MAX && errno == ERANGE, "strtol clamps with ERANGE");
    errno = 0;
    check(strtoul("-99999999999", NULL, 10) == ULONG_MAX && errno == ERANGE
          && strtoul("-1", NULL, 10) == ULONG_MAX && strtoull("-99999999999999999999", NULL, 10) == ULLONG_MAX,
          "strtoul out of range is ULONG_MAX whatever the sign");
    int sv = 0;
    check(sscanf("42", "%d", &sv) == 1 && sv == 42, "sscanf reads a short number");
    check(atoi("  77") == 77 && abs(-5) == 5 && strtoull("18446744073709551615", NULL, 10) == ULLONG_MAX,
          "atoi, abs, strtoull");
    volatile unsigned long long big = 1000000000000000007ULL;
    volatile long long neg = -1000000000000LL;
    check(big / 1000000007ULL == 999999993ULL && big % 1000000007ULL == 56ULL,
          "64-bit unsigned division and remainder");
    check(neg / 7 == -142857142857LL && neg % 7 == -1LL, "64-bit signed division and remainder");
    int values[] = { 5, -3, 99, 0, 42, -3, 7, 18, 1, 2 };
    qsort(values, 10, sizeof values[0], compare_ints);
    int sorted = 1;
    for (int i = 1; i < 10; i++) sorted &= values[i - 1] <= values[i];
    int key = 42;
    check(sorted && bsearch(&key, values, 10, sizeof key, compare_ints) == &values[8], "qsort and bsearch");
    check(isalpha('q') && !isalpha('1') && isspace('\t') && toupper('a') == 'A', "ctype");
}

/* ── The heap ───────────────────────────────────────────────────────── */
static void test_heap(void)
{
    enum { COUNT = 400 };
    unsigned char *blocks[COUNT];
    int ok = 1;
    for (int i = 0; i < COUNT; i++) {
        size_t size = 1 + (size_t)(i * 37 % 3000);
        blocks[i] = malloc(size);
        if (!blocks[i] || ((uintptr_t)blocks[i] & 15)) { ok = 0; break; }
        memset(blocks[i], i & 0xff, size);
    }
    check(ok, "400 allocations, each 16-byte aligned");
    for (int i = 0; ok && i < COUNT; i += 2) { free(blocks[i]); blocks[i] = NULL; }
    for (int i = 1; ok && i < COUNT; i += 2) {
        size_t size = 1 + (size_t)(i * 37 % 3000);
        for (size_t j = 0; j < size; j++) ok &= blocks[i][j] == (unsigned char)(i & 0xff);
    }
    check(ok, "freeing every other block leaves the rest intact");
    unsigned char *grown = realloc(blocks[1], 20000);
    ok = grown != NULL;
    for (size_t j = 0; ok && j < 1 + 37 % 3000; j++) ok &= grown[j] == 1;
    blocks[1] = grown;
    check(ok, "realloc keeps the contents");
    for (int i = 1; i < COUNT; i += 2) free(blocks[i]);
    unsigned char *large = malloc(3u << 20);
    check(large && (large[0] = 1, large[(3u << 20) - 1] = 2, large[(3u << 20) - 1] == 2),
          "a 3 MB allocation is usable");
    free(large);
    int *zeros = calloc(1000, sizeof *zeros);
    ok = zeros != NULL;
    for (int i = 0; ok && i < 1000; i++) ok &= zeros[i] == 0;
    check(ok, "calloc zeroes");
    free(zeros);
}

/* ── fma, the neighbours, remquo, erf, gamma, <fenv.h> ──────────────── */
static int rel_near(double got, double want, double tol) { return fabs(got - want) <= tol * fabs(want); }

static void test_math_last(void)
{
    volatile double a = 1 + 0x1p-30, b = 1 - 0x1p-30;
    check(fma(a, b, -1.0) == -0x1p-60 && fma(1.0, 1.0, 1e-300) == 1.0 && fma(2.0, 3.0, -6.0) == 0 && !signbit(fma(2.0, 3.0, -6.0))
          && fmaf(1 + 0x1p-12f, 1 - 0x1p-12f, -1.0f) == -0x1p-24f && fmal(1 + 0x1p-40L, 1 - 0x1p-40L, -1.0L) == -0x1p-80L,
          "fma, fmaf and fmal rounded once (the product's low bits kept)");
    int q = 0;
    double r = remquo(10.0, 3.0, &q);
    check(nextafter(1.0, 2.0) == 1 + 0x1p-52 && nextafter(0.0, 1.0) == 0x1p-1074 && nextafter(1.0, 0.0) == 1 - 0x1p-53
          && nextafterl(1.0L, 2.0L) == 1 + 0x1p-63L && nextafterf(1.0f, 2.0f) == 1 + 0x1p-23f && nexttoward(1.0, 2.0L) == 1 + 0x1p-52
          && r == 1 && q == 3 && remquo(-10.0, 3.0, &q) == -1 && q == -3,
          "nextafter, nexttoward and remquo exact");
    check(rel_near(erf(1.0), 0.84270079294971486934, 1e-15) && rel_near(erfc(3.0), 2.2090496998585441373e-05, 1e-15)
          && rel_near(erf(-0.5), -0.52049987781304653768, 1e-15) && tgamma(5.0) == 24 && tgamma(21.0) == 2432902008176640000.0
          && rel_near(tgamma(0.5), 1.7724538509055160273, 1e-15) && rel_near(lgamma(10.0), 12.801827480081469611, 1e-15)
          && lgamma(1.0) == 0 && rel_near(tgamma(-1.5), 2.3632718012073547031, 1e-15) && isnan(nan("")),
          "erf, erfc, tgamma, lgamma and nan");
    fesetround(FE_DOWNWARD);
    volatile double two_and_half = 2.5;
    int down = fegetround() == FE_DOWNWARD && rint(two_and_half) == 2 && rint(-two_and_half) == -3 && lrint(-two_and_half) == -3;
    fesetround(FE_TONEAREST);
    check(down && fegetround() == FE_TONEAREST && rint(two_and_half) == 2 && rint(3.5) == 4,
          "fesetround reaches rint and lrint, and back to nearest");
    feclearexcept(FE_ALL_EXCEPT);
    volatile double zero = 0.0, one = 1.0;
    volatile double inf = one / zero;
    int raised = fetestexcept(FE_DIVBYZERO) != 0 && isinf(inf);
    feclearexcept(FE_ALL_EXCEPT);
    volatile double nb = nearbyint(two_and_half);
    fenv_t env;
    check(raised && fetestexcept(FE_ALL_EXCEPT) == 0 && nb == 2 && feholdexcept(&env) == 0 && feupdateenv(&env) == 0
          && fesetenv(FE_DFL_ENV) == 0,
          "<fenv.h>: a division by zero's flag, nearbyint without inexact, the environment saved and restored");
}

/* ── strtof, strtold, <inttypes.h>, <wchar.h> ───────────────────────── */
static void test_c99_conversions(void)
{
    char *end;
    errno = 0;
    float f1 = strtof("0.1", &end), fmax = strtof("3.4028234663852886e38", NULL);
    /* Just above the half-way point between 1 and the next float: read
     * through double it lands on the half-way point and ties to even. */
    float fdr = strtof("1.00000005960464477550", NULL);
    int in_range = errno == 0;
    /* The least float: what is left of a number with more digits. */
    float fmin = strtof("1.4e-45", NULL);
    check(bitsf(f1) == 0x3DCCCCCDU && *end == 0 && bitsf(fmax) == 0x7F7FFFFFU && in_range
          && bitsf(fdr) == 0x3F800001U && bitsf(fmin) == 0x00000001U && errno == ERANGE, "strtof correctly rounded (not through double)");
    errno = 0;
    float fbig = strtof("3.5e38", NULL);
    int fbig_range = isinf(fbig) && errno == ERANGE;
    errno = 0;
    check(fbig_range && strtof("1e-46", NULL) == 0 && errno == ERANGE && strtof("0x1.8p3", NULL) == 12.0f,
          "strtof's range errors and hexadecimal input");
    errno = 0;
    check(strtold("0.1", NULL) == 0.1L && strtold("1e4000", NULL) == 1e4000L
          && strtold("1.18973149535723176502e+4932", NULL) == 1.18973149535723176502e+4932L
          && strtold("123456789012345678901234567890", NULL) == 123456789012345678901234567890.0L && errno == 0
          && strtold("3.64519953188247460253e-4951", NULL) == 3.64519953188247460253e-4951L && errno == ERANGE,
          "strtold to long double's precision and range");
    errno = 0;
    long double lbig = strtold("1e5000", NULL);
    check(isinf(lbig) && errno == ERANGE && strtod("0.1", NULL) == 0.1, "strtold's overflow; strtod unchanged");
    char buf[64];
    int64_t big = -1234567890123LL;
    snprintf(buf, sizeof buf, "%" PRId64 " %" PRIx32 " %" PRIuMAX, big, (uint32_t)0xBEEF, (uintmax_t)UINT64_MAX);
    check(strcmp(buf, "-1234567890123 beef 18446744073709551615") == 0
          && strtoimax("-9223372036854775808", NULL, 10) == INT64_MIN && imaxabs(-5) == 5 && imaxdiv(17, 5).rem == 2,
          "<inttypes.h>: PRId64 and friends, strtoimax, imaxabs, imaxdiv");
    const wchar_t *w = L"warp";
    wchar_t copy[8];
    wmemcpy(copy, w, 5);
    check(wcslen(w) == 4 && wcscmp(copy, w) == 0 && wcschr(w, L'r') == w + 2 && wmemcmp(w, L"wars", 4) < 0,
          "<wchar.h>: wcslen, wcscmp, wcschr, wmemcpy, wmemcmp");
}

/* ── Calls declared 2026-12-11 ──────────────────────────────────────── */
/* DosQuerySysState takes six arguments (Open Watcom's bsedos.h): Warpine
 * keeps no such record and says so, after reading them all; DosDebug
 * without a buffer is refused, and an unknown function of DosFSCtl. */
static void test_system_calls(void)
{
    char buf[64];
    ULONG cb = 0, cbp = 0;
    check(DosQuerySysState(0x1, 0, 0, 0, buf, sizeof buf) == ERROR_INVALID_FUNCTION
          && DosDebug(NULL) == ERROR_INVALID_PARAMETER
          && DosFSCtl(buf, sizeof buf, &cb, NULL, 0, &cbp, 0x8000, "C:", (HFILE)-1, 2) == ERROR_INVALID_FUNCTION,
          "DosQuerySysState, DosDebug and DosFSCtl as declared");
}

/* ── Streams on OS/2 files ──────────────────────────────────────────── */
/* perror's line, read back: standard error sent to a file for the call. */
static void test_perror(void)
{
    const char *path = "C:\\SDKERR.TXT";
    FILE *f = fopen(path, "w");
    HFILE saved = (HFILE)-1, two = 2;
    int ok = f != NULL && DosDupHandle(2, &saved) == NO_ERROR;
    if (f) fclose(f);
    HFILE out = 0;
    ULONG action;
    ok = ok && DosOpen(path, &out, &action, 0, FILE_NORMAL, OPEN_ACTION_REPLACE_IF_EXISTS | OPEN_ACTION_CREATE_IF_NEW,
                       OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
         && DosDupHandle(out, &two) == NO_ERROR;
    if (ok) {
        errno = ENOENT;
        perror("c_sdk_test");
        DosDupHandle(saved, &two);
        DosClose(out);
    }
    if (saved != (HFILE)-1) DosClose(saved);
    char line[64] = "";
    f = ok ? fopen(path, "r") : NULL;
    ok = f != NULL && fgets(line, sizeof line, f) != NULL;
    if (f) fclose(f);
    check(ok && !strcmp(line, "c_sdk_test: No such file or directory\n"), "perror writes its prefix and errno's message");
    remove(path);
}

static void test_files(void)
{
    const char *path = "C:\\SDKTEST.TXT";
    FILE *f = fopen(path, "w");
    check(f != NULL, "fopen for writing");
    if (!f) return;
    for (int i = 1; i <= 3; i++) fprintf(f, "line %d\n", i);
    fputs("last", f);
    check(fclose(f) == 0, "fclose");

    f = fopen(path, "r");
    char line[32];
    int ok = f != NULL;
    ok = ok && fgets(line, sizeof line, f) && !strcmp(line, "line 1\n");
    ok = ok && fgets(line, sizeof line, f) && !strcmp(line, "line 2\n");
    long at = ok ? ftell(f) : -1;
    check(ok && at == 14, "fgets and ftell");
    ok = ok && fgets(line, sizeof line, f) && fgets(line, sizeof line, f) && !strcmp(line, "last");
    check(ok && fgets(line, sizeof line, f) == NULL && feof(f), "end of file");
    ok = ok && fseek(f, at, SEEK_SET) == 0 && fgetc(f) == 'l' && ungetc('L', f) == 'L'
         && fread(line, 1, 6, f) == 6 && !memcmp(line, "Line 3", 6);
    check(ok, "fseek, fgetc, ungetc, fread");
    fpos_t mark;
    ok = ok && fgetpos(f, &mark) == 0 && fgets(line, sizeof line, f) && fsetpos(f, &mark) == 0
         && fgetc(f) == '\n';
    check(ok, "fgetpos and fsetpos come back to the same place");
    if (f) { setbuf(f, NULL); fclose(f); }

    f = fopen(path, "a");
    if (f) { fputs("!", f); fclose(f); }
    FILESTATUS3 fs;
    check(DosQueryPathInfo(path, FIL_STANDARD, &fs, sizeof fs) == NO_ERROR && fs.cbFile == 26,
          "append mode, the size through DosQueryPathInfo");
    HFILE hf;
    ULONG action, done = 0;
    FHLOCK lock = 0;
    char back[8] = "";
    APIRET rc = DosProtectOpen(path, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                               OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL, &lock);
    rc = rc ? rc : DosProtectRead(hf, back, 4, &done, lock);
    check(rc == NO_ERROR && done == 4 && !memcmp(back, "line", 4)
          && DosProtectRead(hf, back, 4, &done, lock + 1) != NO_ERROR
          && DosProtectClose(hf, lock) == NO_ERROR,
          "DosProtectOpen / Read / Close, and a wrong lock ID is refused");
    check(remove(path) == 0 && fopen(path, "r") == NULL && errno == ENOENT,
          "remove; a missing file sets ENOENT");

    /* At most FOPEN_MAX streams (code review 2026-12-03): one more is
     * refused with EMFILE, and a closed one makes room again. */
    static FILE *many[FOPEN_MAX + 1];
    int opened = 0;
    FILE *w = fopen(path, "w");
    if (w) fclose(w);
    for (int i = 0; i <= FOPEN_MAX; i++) {
        many[i] = fopen(path, "rb");
        if (many[i]) opened++;
    }
    int refused = many[FOPEN_MAX] == NULL && errno == EMFILE && opened == FOPEN_MAX;
    fclose(many[0]);
    many[0] = fopen(path, "rb");
    for (int i = 0; i < FOPEN_MAX; i++) if (many[i]) fclose(many[i]);
    remove(path);
    check(refused && many[0] != NULL, "fopen past FOPEN_MAX fails with EMFILE");
}

/* ── scanf from streams, freopen, temporary files (round nine T3) ──── */
/* The files matching `pattern`. */
static int count_files(const char *pattern)
{
    HDIR dir = HDIR_CREATE;
    FILEFINDBUF3 found;
    ULONG n = 1;
    int count = 0;
    if (DosFindFirst(pattern, &dir, FILE_NORMAL, &found, sizeof found, &n, FIL_STANDARD) != NO_ERROR) return 0;
    do count++; while (n = 1, DosFindNext(dir, &found, sizeof found, &n) == NO_ERROR);
    DosFindClose(dir);
    return count;
}

static void test_temp_files(void);

static void test_scanf_streams(void)
{
    char word[16] = "", set[8] = "", chars[4] = "";
    int a = 0, b = 0, n = 0;
    double d = 0;
    check(sscanf("abcXYZ!", "%[a-c]%[XYZ]%n", set, word, &n) == 2 && !strcmp(set, "abc") && !strcmp(word, "XYZ")
          && n == 6, "sscanf's %[ sets and %n");
    check(sscanf("12abc", "%d%s", &a, word) == 2 && a == 12 && !strcmp(word, "abc")
          && sscanf("1e5x", "%lf%c", &d, chars) == 2 && d == 100000.0 && chars[0] == 'x',
          "sscanf steps back over what a number did not use");
    check(sscanf("0x1F 017", "%i %i", &a, &b) == 2 && a == 31 && b == 15
          && sscanf("[^]]", "[%[^]]]", set) == 1 && !strcmp(set, "^"), "sscanf's %i bases and a negated set");
    check(sscanf("", "%d", &a) == EOF && sscanf("x", "%d", &a) == 0, "sscanf: EOF at the end, 0 on no match");
    {
        static char digits[400];
        long long wide = 0;
        size_t size = 0;
        ptrdiff_t diff = 0;
        intmax_t max = 0;
        long double ld = 0;
        void *ptr = NULL, *back = NULL;
        float f = 0;
        memset(digits, '0', 300);
        strcpy(digits + 300, "42 7");
        check(sscanf(digits, "%lld %d", &wide, &a) == 2 && wide == 42 && a == 7
              && sscanf(digits, "%lf %d", &d, &a) == 2 && d == 42.0 && a == 7, "sscanf reads a number of any length whole");
        check(sscanf("5 -6 7 0.5", "%zu %td %jd %Lf", &size, &diff, &max, &ld) == 4 && size == 5 && diff == -6 && max == 7
              && ld == 0.5L, "sscanf's z t j and L");
        ptr = digits;
        char at[24];
        snprintf(at, sizeof at, "%p", ptr);
        check(sscanf(at, "%p", &back) == 1 && back == ptr && sscanf("0x1.8p1z", "%a%c", &f, chars) == 2 && f == 3.0f
              && chars[0] == 'z' && sscanf("2.5", "%F", &f) == 1 && f == 2.5f, "sscanf's %p, %a and %F");
    }

    const char *path = "C:\\SCANF.TXT", *other = "C:\\FREOPEN.TXT";
    FILE *f = fopen(path, "w");
    if (f) { fputs("  42 3.5 word [abc] 0x10\n7 tail", f); fclose(f); }
    f = fopen(path, "r");
    unsigned x = 0;
    int got = f ? fscanf(f, "%d %lf %15s [%7[a-c]] %x", &a, &d, word, set, &x) : -2;
    check(got == 5 && a == 42 && d == 3.5 && !strcmp(word, "word") && !strcmp(set, "abc") && x == 16,
          "fscanf reads numbers, words and sets from a file");
    check(f && fscanf(f, "%d %3c", &b, chars) == 2 && b == 7 && !memcmp(chars, "tai", 3)
          && fgetc(f) == 'l' && fscanf(f, "%d", &b) == EOF, "fscanf goes on where it stopped, EOF at the end");

    /* freopen on a stream of its own: the same stream, another file. */
    FILE *w = fopen(other, "w");
    if (w) { fputs("reopened", w); fclose(w); }
    FILE *again = f ? freopen(other, "r", f) : NULL;
    char line[32] = "";
    check(again == f && fgets(line, sizeof line, again) && !strcmp(line, "reopened"),
          "freopen opens another file on the same stream");
    check(again && freopen(NULL, "w", again) == NULL, "freopen of no file refuses a mode the handle lacks");

    /* freopen of stderr keeps handle 2: what DosWrite writes there goes
     * to the file too. */
    HFILE saved = (HFILE)-1, two = 2;
    int ok = DosDupHandle(2, &saved) == NO_ERROR && freopen(other, "w", stderr) == stderr;
    if (ok) {
        ULONG wrote;
        fputs("stream,", stderr);
        DosWrite(2, "handle", 6, &wrote);
        DosDupHandle(saved, &two);
    }
    if (saved != (HFILE)-1) DosClose(saved);
    f = ok ? fopen(other, "r") : NULL;
    ok = f && fgets(line, sizeof line, f) && !strcmp(line, "stream,handle");
    if (f) fclose(f);
    check(ok, "freopen of stderr keeps its handle number");

    /* freopen of stdin: handle 0 reads the new file, through the stream
     * and DosRead alike (its number was not handed back and closed). */
    HFILE saved_in = (HFILE)-1, zero = 0;
    ok = DosDupHandle(0, &saved_in) == NO_ERROR && freopen(other, "r", stdin) == stdin;
    char head[8] = "";
    ULONG got_in = 0;
    ok = ok && fgetc(stdin) == 's' && DosSetFilePtr(0, 1, FILE_BEGIN, &got_in) == NO_ERROR
         && DosRead(0, head, 5, &got_in) == NO_ERROR && got_in == 5 && !memcmp(head, "tream", 5);
    if (saved_in != (HFILE)-1) { DosDupHandle(saved_in, &zero); DosClose(saved_in); }
    check(ok, "freopen of stdin keeps handle 0 on the new file");

    /* A failed freopen closes its stream and gives its slot back: more of
     * them than FOPEN_MAX leave fopen working. */
    ok = 1;
    for (int i = 0; i < FOPEN_MAX + 8 && ok; i++) {
        FILE *g = fopen(other, "r");
        ok = g && freopen("C:\\NO\\SUCH\\FILE.TXT", "r", g) == NULL;
    }
    f = ok ? fopen(other, "r") : NULL;
    check(f != NULL, "failed freopens give their slots back");
    if (f) fclose(f);
    remove(path);
    remove(other);

    test_temp_files();
}

/* tmpnam: names no file has, in TMP's folder; tmpfile: such a file,
 * gone when it closes. A package's process has its own TMP, in its data
 * folder (round nine follow-ups): the `tmp` mode runs only these. */
static void test_temp_files(void)
{
    const char *dir = getenv("TMP");
    char pattern[CCHMAXPATH], line[32];
    if (!dir || !*dir || strlen(dir) + 12 > sizeof pattern) dir = "C:\\TMP";
    DosCreateDir((PSZ)dir, NULL);
    snprintf(pattern, sizeof pattern, "%s\\T*.TMP", dir);
    size_t dlen = strlen(dir);
    char n1[L_tmpnam], n2[L_tmpnam];
    FILESTATUS3 st;
    check(tmpnam(n1) == n1 && tmpnam(n2) == n2 && strcmp(n1, n2)
          && !strncmp(n1, dir, dlen) && n1[dlen] == '\\' && n1[dlen + 1] == 'T'
          && DosQueryPathInfo(n1, FIL_STANDARD, &st, sizeof st) != NO_ERROR && tmpnam(NULL) != NULL,
          "tmpnam gives names no file has, in TMP's folder");
    int before = count_files(pattern);
    FILE *t = tmpfile();
    int during = count_files(pattern);
    int ok = t && fputs("temporary", t) == 0 && fseek(t, 0, SEEK_SET) == 0 && fgets(line, sizeof line, t)
             && !strcmp(line, "temporary");
    if (t) fclose(t);
    check(ok && during == before + 1 && count_files(pattern) == before,
          "tmpfile reads back what it was given and is removed when it closes");
}

/* ── What libc++'s C headers name (round nine T3) ───────────────────── */
static void quick_noop(void) {}

static void test_c_extras(void)
{
    char x[8];
    check(strcoll("abc", "abd") < 0 && strcoll("b", "b") == 0 && strxfrm(x, "warp", sizeof x) == 4
          && !strcmp(x, "warp") && strxfrm(NULL, "four", 0) == 4, "strcoll and strxfrm in the C locale");
    check(atoll("-9000000000") == -9000000000LL && mblen("a", 1) == 1 && mblen("", 1) == 0 && mblen(NULL, 0) == 0
          && MB_CUR_MAX == 1, "atoll and mblen");
    void *p = aligned_alloc(16, 64);
    errno = 0;
    void *q = aligned_alloc(64, 64);
    check(p && ((uintptr_t)p & 15) == 0 && q == NULL && errno == EINVAL, "aligned_alloc up to the heap's alignment");
    free(p);
    struct timespec ts = { 0, -1 };
    time_t now = time(NULL);
    check(timespec_get(&ts, TIME_UTC) == TIME_UTC && ts.tv_sec >= now && ts.tv_sec - now < 5
          && ts.tv_nsec >= 0 && ts.tv_nsec < 1000000000L, "timespec_get");
    struct tm tm = { 52, 3, 1, 16, 8, 73, 0, 258, 0 };
    check(!strcmp(asctime(&tm), "Sun Sep 16 01:03:52 1973\n") && strlen(ctime(&now)) == 25,
          "asctime's form, ctime's length");
    check(at_quick_exit(quick_noop) == 0, "at_quick_exit registers a function");
    FILESTATUS3 st;
    check(system(NULL) != 0 && system("ECHO system > C:\\SYSTEM.TXT") == 0
          && DosQueryPathInfo("C:\\SYSTEM.TXT", FIL_STANDARD, &st, sizeof st) == NO_ERROR,
          "system runs a command through CMD.EXE");
    remove("C:\\SYSTEM.TXT");
}

/* ── Threads, semaphores and callbacks ──────────────────────────────── */
static HEV ready;
static HMTX lock;
static volatile int counter;
static volatile int thread_aligned;
static volatile int thread_errno_at_start = -1, thread_errno_kept = 1;

static void APIENTRY worker(ULONG arg)
{
    _Alignas(16) unsigned char probe[16];
    __asm__ volatile("" : : "r"(probe) : "memory");
    thread_aligned = ((uintptr_t)probe & 15) == 0;
    thread_errno_at_start = errno;
    errno = EDOM;
    for (ULONG i = 0; i < arg; i++) {
        DosRequestMutexSem(lock, SEM_INDEFINITE_WAIT);
        counter = counter + 1;
        DosReleaseMutexSem(lock);
    }
    if (errno != EDOM) thread_errno_kept = 0;
    DosPostEventSem(ready);
}

static void test_threads(void)
{
    check(DosCreateEventSem(NULL, &ready, 0, FALSE) == NO_ERROR
          && DosCreateMutexSem(NULL, &lock, 0, FALSE) == NO_ERROR, "semaphores created");
    TID tids[2];
    int ok = 1;
    errno = ERANGE;
    for (int i = 0; i < 2; i++)
        ok &= DosCreateThread(&tids[i], worker, 500, CREATE_READY | STACK_COMMITTED, 65536) == NO_ERROR;
    for (int i = 0; ok && i < 2; i++) ok &= DosWaitThread(&tids[i], DCWW_WAIT) == NO_ERROR;
    check(ok && counter == 1000, "two threads count to 1000 under a mutex");
    check(thread_aligned, "a thread entered on a 4-byte stack realigns for 16-byte locals");
    check(thread_errno_at_start == 0 && thread_errno_kept && errno == ERANGE,
          "errno is per thread: a new thread starts at 0, and its EDOM leaves this thread's ERANGE");
    ULONG posts = 0;
    check(DosQueryEventSem(ready, &posts) == NO_ERROR && posts == 2, "the event semaphore was posted twice");
    DosCloseEventSem(ready);
    DosCloseMutexSem(lock);
}

#define XCPT_SDK_TEST 0xE0005D4BUL
static volatile ULONG seen_exception, seen_eip;

static ULONG APIENTRY handler(PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                              PCONTEXTRECORD ctx, PVOID dispatch)
{
    (void)reg; (void)dispatch;
    if (rep->ExceptionNum != XCPT_SDK_TEST) return XCPT_CONTINUE_SEARCH;
    seen_exception = rep->ExceptionInfo[0];
    seen_eip = ctx->ctx_RegEip;
    return XCPT_CONTINUE_EXECUTION;
}

static void test_exceptions(void)
{
    EXCEPTIONREGISTRATIONRECORD rec = { 0, handler };
    check(DosSetExceptionHandler(&rec) == NO_ERROR, "DosSetExceptionHandler");
    EXCEPTIONREPORTRECORD rep;
    memset(&rep, 0, sizeof rep);
    rep.ExceptionNum = XCPT_SDK_TEST;
    rep.cParameters = 1;
    rep.ExceptionInfo[0] = 0x5D4B;
    APIRET rc = DosRaiseException(&rep);
    check(rc == NO_ERROR && seen_exception == 0x5D4B && seen_eip != 0,
          "a raised exception reaches the handler and continues");
    check(DosUnsetExceptionHandler(&rec) == NO_ERROR, "DosUnsetExceptionHandler");
}

/* ── The Pascal-order subsystem calls ───────────────────────────────── */
/* Call VioGetCurPos by hand, as a Pascal caller does: the arguments pushed
 * left to right and nothing removed afterwards. Returns how far ESP moved
 * across the call (0 when the callee removed its 12 bytes). */
static long pascal_call_esp_delta(USHORT *row, USHORT *col)
{
    long delta;
    __asm__ volatile(
        "movl %%esp, %%esi\n\t"
        "pushl %%ebx\n\t"       /* pusRow */
        "pushl %%edi\n\t"       /* pusColumn */
        "pushl $0\n\t"          /* hvio */
        "call VioGetCurPos\n\t"
        "movl %%esp, %%ecx\n\t"
        "subl %%esi, %%ecx\n\t"
        "movl %%esi, %%esp"
        : "=c"(delta)
        : "b"(row), "D"(col)
        : "eax", "edx", "esi", "memory");
    return delta;
}

static void test_vio(void)
{
    VIOMODEINFO mode;
    mode.cb = sizeof mode;
    check(VioGetMode(&mode, 0) == NO_ERROR && mode.col >= 40 && mode.row >= 25, "VioGetMode");
    APIRET16 rc = VioSetCurPos(3, 7, 0);
    USHORT row = 0, col = 0;
    rc |= VioGetCurPos(&row, &col, 0);
    check(rc == NO_ERROR && row == 3 && col == 7, "VioSetCurPos / VioGetCurPos keep row and column apart");
    /* Printing the line above moved the cursor: put it back first. */
    row = col = 0;
    rc = VioSetCurPos(3, 7, 0);
    long delta = pascal_call_esp_delta(&row, &col);
    check(rc == NO_ERROR && delta == 0 && row == 3 && col == 7, "a hand-made Pascal call: the callee removes the arguments");
    static const char cells[] = { 'S', 0x1E, 'D', 0x2F, 'K', 0x4E };
    char back[sizeof cells];
    USHORT cb = sizeof back;
    rc = VioWrtCellStr(cells, sizeof cells, 5, 10, 0);
    rc |= VioReadCellStr(back, &cb, 5, 10, 0);
    check(rc == NO_ERROR && cb == sizeof cells && !memcmp(back, cells, sizeof cells),
          "VioWrtCellStr / VioReadCellStr round trip");
    BYTE attr = 0x17;
    rc = VioWrtCharStrAtt("ab", 2, 6, 0, &attr, 0);
    cb = 4;
    rc |= VioReadCellStr(back, &cb, 6, 0, 0);
    check(rc == NO_ERROR && back[0] == 'a' && (BYTE)back[1] == 0x17 && back[2] == 'b',
          "VioWrtCharStrAtt writes characters with the attribute");
}

/* WrpQueryVersion (WARPINE.61, ADR-0245); the test compares the version. */
static void test_version(void)
{
    WRPVERSION ver = { sizeof ver, 0, 0, 0 };
    ULONG aulOld[3] = { 2 * sizeof(ULONG), 0, 0x5A5A5A5A };    /* a program that knows ulMajor alone */

    check(WrpQueryVersion(&ver) == NO_ERROR && ver.cb == sizeof ver, "WrpQueryVersion fills its structure");
    printf("c_sdk_test: on Warpine %lu.%lu.%lu\n", (unsigned long)ver.ulMajor, (unsigned long)ver.ulMinor, (unsigned long)ver.ulPatch);
    check(WrpQueryVersion((PWRPVERSION)aulOld) == NO_ERROR && aulOld[1] == ver.ulMajor && aulOld[2] == 0x5A5A5A5A,
          "... and no more of a shorter one than it holds");
    ver.cb = sizeof(ULONG);
    check(WrpQueryVersion(&ver) == ERROR_INVALID_PARAMETER, "... and refuses one without a field");
}

/* Time past 2038 (WARPINE.1 to 4, ADR-0246): a second that 32 bits hold no
 * more, there and back. */
static void test_wide_time(void)
{
    LONGLONG now = 0, then = 0x80000000LL + 86400, back = 0;
    DATETIME dt;

    check(WrpGetDateTime64(&dt, &now) == NO_ERROR && now > 0 && WrpMakeTime64(&dt, &back) == NO_ERROR && back == now,
          "WrpGetDateTime64 gives one reading as seconds and as a date");
    check(WrpLocalTime64(&then, &dt) == NO_ERROR && dt.year == 2038 && WrpMakeTime64(&dt, &back) == NO_ERROR && back == then,
          "a second past what 32 bits hold has its date, and back");
    dt.month = 13;
    check(WrpMakeTime64(&dt, &back) == ERROR_TS_DATETIME && WrpTime64(NULL) == ERROR_INVALID_PARAMETER,
          "... no thirteenth month, and no NULL");
}

/* Warpine's memory calls with 64-bit sizes from a 32-bit program
 * (WARPINE.48 to 50, ADR-0210 addendum 2026-12-20): the sizes ULONGLONGs
 * behind a pointer, the calls as DosAllocMem / DosSetMem / DosQueryMem,
 * and no room for 4 GB. */
static void test_wide_memory(void)
{
    PVOID p = NULL;
    ULONGLONG cb = 0x2001, big = 0x100000000ULL, both = 0x1000;
    ULONG flags = 0;
    APIRET rc = WrpAllocMem(&p, &cb, PAG_READ | PAG_WRITE | PAG_COMMIT);
    check(rc == NO_ERROR && p != NULL && cb == 0x3000, "WrpAllocMem gives a block and writes its size in whole pages back");
    if (rc != NO_ERROR) return;
    memset(p, 0x5A, 0x3000);
    cb = 0x1000;
    rc = WrpSetMem((char *)p + 0x1000, &cb, PAG_READ);
    cb = ~0ULL;
    check(rc == NO_ERROR && WrpQueryMem(p, &cb, &flags) == NO_ERROR && cb == 0x1000
          && flags == (PAG_COMMIT | PAG_READ | PAG_WRITE | PAG_BASE),
          "WrpSetMem changes a page; WrpQueryMem tells the run before it");
    cb = ~0ULL;
    check(WrpQueryMem((char *)p + 0x1000, &cb, &flags) == NO_ERROR && cb == 0x1000 && flags == (PAG_COMMIT | PAG_READ),
          "... and the changed page");
    check(WrpSetMem(p, &big, PAG_READ) == ERROR_CROSSES_OBJECT_BOUNDARY && DosFreeMem(p) == NO_ERROR,
          "a size of 4 GB is in no block of a 32-bit program; DosFreeMem frees the block");
    p = NULL;
    check(WrpAllocMem(&p, &big, PAG_READ | PAG_WRITE) == ERROR_NOT_ENOUGH_MEMORY && p == NULL && big == 0x100000000ULL
          && WrpAllocMem((PPVOID)&both, &both, PAG_READ | PAG_WRITE) == ERROR_INVALID_PARAMETER && both == 0x1000,
          "WrpAllocMem of 4 GB: no memory; one place for the size and the address refused");
}

int main(int argc, char **argv, char **envp)
{
#ifdef __clang__
    puts("c_sdk_test: built by clang");
#else
    puts("c_sdk_test: built by gcc");
#endif
    if (argc == 2 && !strcmp(argv[1], "tmp")) {
        printf("c_sdk_test: TMP=%s\n", getenv("TMP") ? getenv("TMP") : "");
        test_temp_files();
        printf("c_sdk_test: done %d/%d\n", passed, total);
        return passed == total ? 0 : 1;
    }
    test_startup(argc, argv, envp);
    test_strings();
    test_floats();
    test_hex_floats();
    test_strtod();
    test_math();
    test_math_c99();
    test_c99_conversions();
    test_math_last();
    test_system_calls();
    test_numbers();
    test_heap();
    test_files();
    test_perror();
    test_scanf_streams();
    test_c_extras();
    test_threads();
    test_exceptions();
    test_vio();
    test_wide_memory();
    test_version();
    test_wide_time();
    printf("c_sdk_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
