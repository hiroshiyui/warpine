/* SPDX-License-Identifier: GPL-3.0-or-later */
/* mathfl.c - Warpine's small C runtime (ADR-0100 addendum 2026-12-11):
 * <math.h>'s float and long double functions, and the C99 functions
 * beyond the double ones of math.c, for each of the three types.
 *
 * long double is the x87's 80-bit extended type, so its functions are the
 * x87's own instructions with the edge cases math.c gives the double ones,
 * at long double's range. A float function is its double one, rounded:
 * double carries 29 more bits than float, so the result is the correctly
 * rounded float but in rare double-rounding cases; a result too large for
 * float is a range error, as the double function's would be for double. */
#include <math.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <limits.h>
#include <fenv.h>

#include "libc_internal.h"

/* ── The x87 ────────────────────────────────────────────────────────── */

/* The rounding-control field of the x87 control word. */
#define FPU_RC_MASK    0x0C00
#define FPU_RC_NEAREST 0x0000
#define FPU_RC_DOWN    0x0400
#define FPU_RC_UP      0x0800
#define FPU_RC_ZERO    0x0C00
#define FPU_SW_C2      0x0400

/* x rounded to an integer in rounding mode `rc` (frndint). */
static long double round_mode(long double x, unsigned short rc)
{
    unsigned short saved, cw;
    long double r;
    __asm__ volatile("fnstcw %0" : "=m"(saved));
    cw = (unsigned short)((saved & ~FPU_RC_MASK) | rc);
    __asm__ volatile("fldcw %0" : : "m"(cw));
    __asm__ volatile("frndint" : "=t"(r) : "0"(x));
    __asm__ volatile("fldcw %0" : : "m"(saved));
    return r;
}

/* 2^x for a finite x: f2xm1 on the fraction, fscale by the integer. */
static long double exp2_x87(long double x)
{
    long double i, f, r;
    __asm__("frndint" : "=t"(i) : "0"(x));
    f = x - i;
    __asm__("f2xm1" : "=t"(r) : "0"(f));
    r += 1.0L;
    __asm__("fscale" : "=t"(r) : "0"(r), "u"(i));
    return r;
}

static long double log2_x87(long double x)
{
    long double r;
    __asm__("fyl2x" : "=t"(r) : "0"(x), "u"(1.0L) : "st(1)");
    return r;
}

/* log2(1 + x) for |x| < 1 - sqrt(2)/2, without losing x's low bits. */
static long double log2p1_x87(long double x)
{
    long double r;
    __asm__("fyl2xp1" : "=t"(r) : "0"(x), "u"(1.0L) : "st(1)");
    return r;
}

#define LOG2E_L 1.4426950408889634073599246810018921L
#define LN2_L   0.6931471805599453094172321214581766L
#define LG2_L   0.3010299956639811952137388947244930L   /* log10(2) */

/* The largest |x| for which expl(x) and its kin stay finite / nonzero,
 * with a margin: past them the result is HUGE_VALL or 0 with ERANGE. */
#define EXPL_OVERFLOW  11357.0L
#define EXPL_UNDERFLOW -11400.0L
#define POWL_LIMIT     16500.0L      /* log2 of the result */

/* fsin, fcos and fptan take |x| < 2^63 only: larger x is reduced by 2*pi
 * first (fprem1, repeated while C2 is set), as math.c does for double. */
#define TRIG_ARG_LIMIT 0x1p63L

static long double trig_arg(long double x)
{
    long double r = x;
    if (fabsl(x) < TRIG_ARG_LIMIT) return r;
    __asm__("fldpi\n\t"
            "fadd %%st(0), %%st(0)\n\t"
            "fxch %%st(1)\n"
            "1:\n\t"
            "fprem1\n\t"
            "fnstsw %%ax\n\t"
            "testw %[c2], %%ax\n\t"
            "jnz 1b\n\t"
            "fstp %%st(1)"
            : "+t"(r) : [c2] "i"(FPU_SW_C2) : "ax", "cc");
    return r;
}

/* ── long double ────────────────────────────────────────────────────── */

long double fabsl(long double x) { return __builtin_fabsl(x); }
long double copysignl(long double x, long double y) { return __builtin_copysignl(x, y); }

long double sqrtl(long double x)
{
    if (x < 0) { errno = EDOM; return NAN; }
    long double r;
    __asm__("fsqrt" : "=t"(r) : "0"(x));
    return r;
}

long double truncl(long double x) { return isinf(x) ? x : round_mode(x, FPU_RC_ZERO); }
long double floorl(long double x) { return isinf(x) ? x : round_mode(x, FPU_RC_DOWN); }
long double ceill(long double x)  { return isinf(x) ? x : round_mode(x, FPU_RC_UP); }
/* In the current rounding mode (fesetround), as C99 asks. */
long double rintl(long double x)
{
    long double r;
    if (isinf(x)) return x;
    __asm__("frndint" : "=t"(r) : "0"(x));
    return r;
}

/* rintl without the inexact exception it may raise. */
long double nearbyintl(long double x)
{
    int had = fetestexcept(FE_INEXACT);
    volatile long double r = rintl(x);
    if (!had) feclearexcept(FE_INEXACT);
    return r;
}

/* Halfway cases away from zero. */
long double roundl(long double x)
{
    long double t = truncl(x);
    if (fabsl(x - t) >= 0.5L) t += (x < 0) ? -1.0L : 1.0L;
    return t;
}

long double modfl(long double x, long double *iptr)
{
    long double t = truncl(x);
    *iptr = t;
    if (isinf(x)) return copysignl(0.0L, x);
    return copysignl(x - t, x);
}

/* fxtract: x = m * 2^e with 1 <= |m| < 2; C's mantissa is half that. */
long double frexpl(long double x, int *exp)
{
    *exp = 0;
    if (x == 0 || isinf(x) || isnan(x)) return x;
    long double m, e;
    __asm__("fxtract" : "=t"(m), "=u"(e) : "0"(x));
    *exp = (int)e + 1;
    return m / 2;
}

long double ldexpl(long double x, int exp)
{
    long double r;
    __asm__("fscale" : "=t"(r) : "0"(x), "u"((long double)exp));
    if ((isinf(r) && !isinf(x)) || (r == 0 && x != 0)) errno = ERANGE;
    return r;
}
long double scalbnl(long double x, int n) { return ldexpl(x, n); }
long double scalblnl(long double x, long n) { return ldexpl(x, n > 100000 ? 100000 : n < -100000 ? -100000 : (int)n); }

long double fmodl(long double x, long double y)
{
    if (y == 0 || isinf(x)) { errno = EDOM; return NAN; }
    if (isnan(x) || isnan(y)) return NAN;
    long double r = x;
    unsigned short sw;
    do {
        __asm__("fprem\n\tfnstsw %1" : "+t"(r), "=a"(sw) : "u"(y));
    } while (sw & FPU_SW_C2);
    return r;
}

/* IEEE's remainder: x - n*y with n the integer nearest x/y (fprem1). */
long double remainderl(long double x, long double y)
{
    if (y == 0 || isinf(x)) { errno = EDOM; return NAN; }
    if (isnan(x) || isnan(y)) return NAN;
    long double r = x;
    unsigned short sw;
    do {
        __asm__("fprem1\n\tfnstsw %1" : "+t"(r), "=a"(sw) : "u"(y));
    } while (sw & FPU_SW_C2);
    return r;
}

/* A result that only a range error makes infinite or zero. */
static long double in_range(long double r)
{
    if (isinf(r) || r == 0) errno = ERANGE;
    return r;
}

long double exp2l(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return x > 0 ? x : 0.0L;
    if (x > 16384.0L) { errno = ERANGE; return HUGE_VALL; }
    if (x < -16446.0L) { errno = ERANGE; return 0.0L; }
    return in_range(exp2_x87(x));
}

long double expl(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return x > 0 ? x : 0.0L;
    if (x > EXPL_OVERFLOW) { errno = ERANGE; return HUGE_VALL; }
    if (x < EXPL_UNDERFLOW) { errno = ERANGE; return 0.0L; }
    return in_range(exp2_x87(x * LOG2E_L));
}

/* e^x - 1: f2xm1 keeps the low bits where |x * log2(e)| < 1. */
long double expm1l(long double x)
{
    long double t = x * LOG2E_L;
    if (isnan(x)) return x;
    if (fabsl(t) < 1.0L) {
        long double r;
        __asm__("f2xm1" : "=t"(r) : "0"(t));
        return r;
    }
    /* (Nothing to see of e^x there, and no error of its own.) */
    return x < -100.0L ? -1.0L : expl(x) - 1.0L;
}

long double log2l(long double x)
{
    if (isnan(x)) return x;
    if (x < 0) { errno = EDOM; return NAN; }
    if (x == 0) { errno = ERANGE; return -HUGE_VALL; }
    if (isinf(x)) return x;
    return log2_x87(x);
}
long double logl(long double x)   { long double l = log2l(x); return isfinite(l) ? l * LN2_L : l; }
long double log10l(long double x) { long double l = log2l(x); return isfinite(l) ? l * LG2_L : l; }

/* log(1 + x): fyl2xp1 where its argument range allows, else log. */
long double log1pl(long double x)
{
    if (isnan(x)) return x;
    if (x < -1) { errno = EDOM; return NAN; }
    if (x == -1) { errno = ERANGE; return -HUGE_VALL; }
    if (fabsl(x) < 0.29L) return log2p1_x87(x) * LN2_L;
    return logl(1.0L + x);
}

long double logbl(long double x)
{
    if (x == 0) { errno = ERANGE; return -HUGE_VALL; }
    if (isinf(x)) return HUGE_VALL;
    if (isnan(x)) return x;
    long double m, e;
    __asm__("fxtract" : "=t"(m), "=u"(e) : "0"(x));
    (void)m;
    return e;
}

int ilogbl(long double x)
{
    if (x == 0 || isnan(x)) { errno = EDOM; return x == 0 ? FP_ILOGB0 : FP_ILOGBNAN; }
    if (isinf(x)) { errno = EDOM; return INT32_MAX; }
    return (int)logbl(x);
}

static int is_integer_l(long double y) { return truncl(y) == y; }
static int is_odd_integer_l(long double y) { return is_integer_l(y) && fmodl(y, 2.0L) != 0; }

long double powl(long double x, long double y)
{
    if (y == 0 || x == 1) return 1.0L;
    if (isnan(x) || isnan(y)) return NAN;
    if (x == 0) {
        if (y < 0) { errno = ERANGE; return is_odd_integer_l(y) ? copysignl(HUGE_VALL, x) : HUGE_VALL; }
        return is_odd_integer_l(y) ? x : 0.0L;
    }
    if (isinf(y)) {
        long double ax = fabsl(x);
        if (ax == 1) return 1.0L;
        return (ax > 1) == (y > 0) ? HUGE_VALL : 0.0L;
    }
    if (isinf(x)) {
        long double r = y > 0 ? HUGE_VALL : 0.0L;
        return x < 0 && is_odd_integer_l(y) ? -r : r;
    }
    int negate = 0;
    if (x < 0) {
        if (!is_integer_l(y)) { errno = EDOM; return NAN; }
        negate = is_odd_integer_l(y);
        x = -x;
    }
    long double l = log2_x87(x) * y, r;
    if (l > POWL_LIMIT) { errno = ERANGE; r = HUGE_VALL; }
    else if (l < -POWL_LIMIT) { errno = ERANGE; r = 0.0L; }
    else r = in_range(exp2_x87(l));
    return negate ? -r : r;
}

long double cbrtl(long double x)
{
    if (x == 0 || isinf(x) || isnan(x)) return x;
    long double r = exp2_x87(log2_x87(fabsl(x)) / 3);
    r -= (r * r * r - fabsl(x)) / (3 * r * r);           /* one Newton step */
    return copysignl(r, x);
}

long double sinl(long double x)
{
    long double r;
    if (isinf(x)) { errno = EDOM; return NAN; }
    __asm__("fsin" : "=t"(r) : "0"(trig_arg(x)));
    return r;
}

long double cosl(long double x)
{
    long double r;
    if (isinf(x)) { errno = EDOM; return NAN; }
    __asm__("fcos" : "=t"(r) : "0"(trig_arg(x)));
    return r;
}

long double tanl(long double x)
{
    long double r, one;
    if (isinf(x)) { errno = EDOM; return NAN; }
    __asm__("fptan" : "=t"(one), "=u"(r) : "0"(trig_arg(x)));
    (void)one;
    return r;
}

long double atan2l(long double y, long double x)
{
    long double r;
    __asm__("fpatan" : "=t"(r) : "0"(x), "u"(y) : "st(1)");
    return r;
}
long double atanl(long double x) { return atan2l(x, 1.0L); }

long double asinl(long double x)
{
    if (x < -1 || x > 1) { errno = EDOM; return NAN; }
    return atan2l(x, sqrtl((1.0L - x) * (1.0L + x)));
}

long double acosl(long double x)
{
    if (x < -1 || x > 1) { errno = EDOM; return NAN; }
    return atan2l(sqrtl((1.0L - x) * (1.0L + x)), x);
}

long double sinhl(long double x)
{
    if (fabsl(x) < 0.5L) { long double e = expm1l(x); return (e + e / (e + 1)) / 2; }
    long double e = expl(fabsl(x));
    return copysignl((e - 1.0L / e) / 2, x);
}

long double coshl(long double x) { long double e = expl(fabsl(x)); return (e + 1.0L / e) / 2; }

long double tanhl(long double x)
{
    if (x > 50) return 1.0L;
    if (x < -50) return -1.0L;
    long double e = expm1l(2 * x);
    return e / (e + 2);
}

long double asinhl(long double x)
{
    long double a = fabsl(x);
    if (isinf(x) || isnan(x)) return x;
    long double r = a < 0x1p32L ? log1pl(a + a * a / (1 + sqrtl(1 + a * a))) : logl(a) + LN2_L;
    return copysignl(r, x);
}

long double acoshl(long double x)
{
    if (x < 1) { errno = EDOM; return NAN; }
    if (isinf(x) || isnan(x)) return x;
    return x < 0x1p32L ? logl(x + sqrtl(x * x - 1)) : logl(x) + LN2_L;
}

long double atanhl(long double x)
{
    if (x < -1 || x > 1) { errno = EDOM; return NAN; }
    if (x == 1 || x == -1) { errno = ERANGE; return copysignl(HUGE_VALL, x); }
    return log1pl(2 * x / (1 - x)) / 2;
}

long double hypotl(long double x, long double y)
{
    if (isinf(x) || isinf(y)) return HUGE_VALL;
    if (isnan(x) || isnan(y)) return NAN;
    long double ax = fabsl(x), ay = fabsl(y);
    if (ax < ay) { long double t = ax; ax = ay; ay = t; }
    if (ax == 0) return 0.0L;
    long double q = ay / ax;
    long double r = ax * sqrtl(1 + q * q);
    if (isinf(r)) errno = ERANGE;
    return r;
}

long double fminl(long double x, long double y) { return isnan(x) ? y : isnan(y) ? x : x < y ? x : y; }
long double fmaxl(long double x, long double y) { return isnan(x) ? y : isnan(y) ? x : x > y ? x : y; }
long double fdiml(long double x, long double y)
{
    if (isnan(x) || isnan(y)) return NAN;
    long double r = x > y ? x - y : 0.0L;
    if (isinf(r) && !isinf(x) && !isinf(y)) errno = ERANGE;
    return r;
}

/* A rounded value as an integer: EDOM, and the nearest there is, for one
 * that no such integer has (C99 7.12.9.5 leaves the value open). */
static long to_long(long double r)
{
    if (r >= (long double)LONG_MIN && r < -(long double)LONG_MIN) return (long)r;
    errno = EDOM;
    return r > 0 ? LONG_MAX : LONG_MIN;
}
static long long to_llong(long double r)
{
    if (r >= (long double)LLONG_MIN && r < -(long double)LLONG_MIN) return (long long)r;
    errno = EDOM;
    return r > 0 ? LLONG_MAX : LLONG_MIN;
}

long lrintl(long double x) { return to_long(rintl(x)); }
long long llrintl(long double x) { return to_llong(rintl(x)); }
long lroundl(long double x) { return to_long(roundl(x)); }
long long llroundl(long double x) { return to_llong(roundl(x)); }

/* ── double: what math.c does not have ──────────────────────────────── */

double copysign(double x, double y) { return __builtin_copysign(x, y); }
double rint(double x) { return (double)rintl(x); }
double nearbyint(double x) { return (double)nearbyintl(x); }
long lrint(double x) { return to_long(rintl(x)); }
long long llrint(double x) { return to_llong(rintl(x)); }
long lround(double x) { return to_long(round(x)); }
long long llround(double x) { return to_llong(round(x)); }
double fmin(double x, double y) { return (double)fminl(x, y); }
double fmax(double x, double y) { return (double)fmaxl(x, y); }
double scalbn(double x, int n) { return ldexp(x, n); }
double scalbln(double x, long n) { return ldexp(x, n > 100000 ? 100000 : n < -100000 ? -100000 : (int)n); }
double remainder(double x, double y) { return (double)remainderl(x, y); }
double logb(double x) { return (double)logbl(x); }
int ilogb(double x) { return ilogbl(x); }

double fdim(double x, double y) { return __libc_narrow(fdiml(x, y)); }

double exp2(double x) { return __libc_narrow(exp2l(x)); }
double expm1(double x) { return __libc_narrow(expm1l(x)); }
double log1p(double x) { return (double)log1pl(x); }
double cbrt(double x) { return (double)cbrtl(x); }
double asinh(double x) { return (double)asinhl(x); }
double acosh(double x) { return (double)acoshl(x); }
double atanh(double x) { return (double)atanhl(x); }

/* ── float: each its double function, rounded ───────────────────────── */

static float narrowf(double r)
{
    float f = (float)r;
    if ((isinf(f) && !isinf(r)) || (f == 0 && r != 0)) errno = ERANGE;
    return f;
}

#define FLOAT1(name) float name##f(float x) { return narrowf(name(x)); }
#define FLOAT2(name) float name##f(float x, float y) { return narrowf(name(x, y)); }

FLOAT1(sqrt) FLOAT1(floor) FLOAT1(ceil) FLOAT1(trunc) FLOAT1(round) FLOAT1(rint) FLOAT1(nearbyint)
FLOAT1(exp) FLOAT1(exp2) FLOAT1(expm1) FLOAT1(log) FLOAT1(log2) FLOAT1(log10) FLOAT1(log1p) FLOAT1(logb) FLOAT1(cbrt)
FLOAT1(sin) FLOAT1(cos) FLOAT1(tan) FLOAT1(asin) FLOAT1(acos) FLOAT1(atan)
FLOAT1(sinh) FLOAT1(cosh) FLOAT1(tanh) FLOAT1(asinh) FLOAT1(acosh) FLOAT1(atanh)
FLOAT2(fmod) FLOAT2(remainder) FLOAT2(pow) FLOAT2(hypot) FLOAT2(fmin) FLOAT2(fmax) FLOAT2(fdim)

/* An angle too small is no error, as in atan2. */
float atan2f(float y, float x) { return (float)atan2(y, x); }
float fabsf(float x) { return __builtin_fabsf(x); }
float copysignf(float x, float y) { return __builtin_copysignf(x, y); }
float modff(float x, float *iptr) { double i; double f = modf(x, &i); *iptr = (float)i; return (float)f; }
float frexpf(float x, int *exp) { return (float)frexp(x, exp); }
float ldexpf(float x, int exp) { return narrowf(ldexp(x, exp)); }
float scalbnf(float x, int n) { return narrowf(ldexp(x, n)); }
float scalblnf(float x, long n) { return narrowf(scalbln(x, n)); }
int ilogbf(float x) { return ilogb(x); }
long lrintf(float x) { return lrint(x); }
long long llrintf(float x) { return llrint(x); }
long lroundf(float x) { return lround(x); }
long long llroundf(float x) { return llround(x); }

/* ── C99's last functions (ADR-0100 addendum 2026-12-11 (3)) ────────── */

/* nextafter: the representable value next to x towards y, on the bits. */
double nextafter(double x, double y)
{
    if (isnan(x) || isnan(y)) return x + y;
    if (x == y) return y;
    if (x == 0) { errno = ERANGE; return copysign(0x1p-1074, y); }
    uint64_t b;
    memcpy(&b, &x, sizeof b);
    if ((x < y) == (x > 0)) b++; else b--;
    double r;
    memcpy(&r, &b, sizeof r);
    if (isinf(r) || r == 0 || !isnormal(r)) errno = ERANGE;
    return r;
}

float nextafterf(float x, float y)
{
    if (isnan(x) || isnan(y)) return x + y;
    if (x == y) return y;
    if (x == 0) { errno = ERANGE; return copysignf(0x1p-149f, y); }
    uint32_t b;
    memcpy(&b, &x, sizeof b);
    if ((x < y) == (x > 0)) b++; else b--;
    float r;
    memcpy(&r, &b, sizeof r);
    if (isinf(r) || r == 0 || !isnormal(r)) errno = ERANGE;
    return r;
}

/* The x87's 80-bit format: a 64-bit mantissa with its integer bit, which
 * a step past all ones or below the integer bit moves the exponent. */
long double nextafterl(long double x, long double y)
{
    if (isnan(x) || isnan(y)) return x + y;
    if (x == y) return y;
    if (x == 0) { errno = ERANGE; return copysignl(0x1p-16445L, y); }
    unsigned char bytes[sizeof(long double)];
    memcpy(bytes, &x, sizeof bytes);
    uint64_t mant;
    uint16_t se;
    memcpy(&mant, bytes, 8);
    memcpy(&se, bytes + 8, 2);
    uint16_t sign = se & 0x8000, field = se & 0x7FFF;
    if ((x < y) == (x > 0)) {                      /* away from zero */
        if (mant == UINT64_MAX) { mant = 1ULL << 63; field++; }
        else if (field == 0 && mant == (1ULL << 63) - 1) { mant = 1ULL << 63; field = 1; }
        else mant++;
    } else {                                       /* towards zero */
        if (field > 1 && mant == 1ULL << 63) { mant = UINT64_MAX; field--; }
        else if (field == 1 && mant == 1ULL << 63) { mant = (1ULL << 63) - 1; field = 0; }
        else mant--;
    }
    if (field == 0x7FFF) mant = 1ULL << 63;        /* infinity */
    se = (uint16_t)(sign | field);
    memcpy(bytes, &mant, 8);
    memcpy(bytes + 8, &se, 2);
    long double r;
    memcpy(&r, bytes, sizeof r);
    if (isinf(r) || r == 0 || !isnormal(r)) errno = ERANGE;
    return r;
}

double nexttoward(double x, long double y)
{
    if (isnan(x) || isnan(y)) return (double)(x + y);
    if ((long double)x == y) return (double)y;
    return nextafter(x, (long double)x < y ? __builtin_inf() : -__builtin_inf());
}

float nexttowardf(float x, long double y)
{
    if (isnan(x) || isnan(y)) return (float)(x + y);
    if ((long double)x == y) return (float)y;
    return nextafterf(x, (long double)x < y ? __builtin_inff() : -__builtin_inff());
}

long double nexttowardl(long double x, long double y) { return nextafterl(x, y); }

/* remquo: the remainder of x / y (as remainder) and the quotient's last
 * three bits with its sign: of the integer nearest x / y, taken from
 * |x| mod 8|y| so a huge quotient needs no integer. */
long double remquol(long double x, long double y, int *quo)
{
    *quo = 0;
    long double r = remainderl(x, y);
    if (isnan(r)) return r;
    long double ax = fabsl(x), ay = fabsl(y);
    long double eight = ay * 8;
    long double t = isinf(eight) ? ax : fmodl(ax, eight);
    /* t - r' = n' |y| with n' the quotient mod 8, r' the remainder of |x|. */
    long double rr = signbit(x) ? -r : r;
    int q = (int)rintl((t - rr) / ay) & 7;
    *quo = (signbit(x) != signbit(y)) ? -q : q;
    return r;
}
double remquo(double x, double y, int *quo) { return (double)remquol(x, y, quo); }
float remquof(float x, float y, int *quo) { return (float)remquol(x, y, quo); }

/* erf and erfc in long double: the Taylor series below 1, the
 * continued fraction of erfc above (Lentz's method). */
#define TWO_OVER_SQRT_PI 1.1283791670955125738961589031215452L
#define ONE_OVER_SQRT_PI 0.5641895835477562869480794515607726L

static long double erf_series(long double x)
{
    long double x2 = x * x, term = x, sum = x;
    for (int n = 1; n < 200; n++) {
        term *= -x2 / n;
        long double add = term / (2 * n + 1);
        sum += add;
        if (fabsl(add) < fabsl(sum) * 1e-21L) break;
    }
    return sum * TWO_OVER_SQRT_PI;
}

/* erfc(x) for x >= 1: exp(-x^2)/sqrt(pi) / (x + (1/2)/(x + 1/(x + (3/2)/(x + ...)))). */
static long double erfc_fraction(long double x)
{
    const long double tiny = 1e-4900L;
    long double f = x, c = x, d = 0;
    for (int n = 1; n < 5000; n++) {
        long double a = n / 2.0L;
        d = x + a * d;
        if (d == 0) d = tiny;
        c = x + a / c;
        if (c == 0) c = tiny;
        d = 1 / d;
        long double delta = c * d;
        f *= delta;
        if (fabsl(delta - 1) < 1e-21L) break;
    }
    return expl(-x * x) * ONE_OVER_SQRT_PI / f;
}

long double erfl(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return copysignl(1.0L, x);
    long double a = fabsl(x);
    if (a < 1) return erf_series(x);
    if (a > 7) return copysignl(1.0L, x);
    return copysignl(1 - erfc_fraction(a), x);
}

long double erfcl(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return x > 0 ? 0.0L : 2.0L;
    if (x < 1) return 1 - erfl(x);
    if (x > 106.6L) { errno = ERANGE; return 0.0L; }
    return erfc_fraction(x);
}

double erf(double x) { return (double)erfl(x); }
float erff(float x) { return (float)erfl(x); }
double erfc(double x)
{
    long double r = erfcl(x);
    if (r != 0 && r < 0x1p-1074L) errno = ERANGE;
    return (double)r;
}
float erfcf(float x)
{
    long double r = erfcl(x);
    if (r != 0 && r < 0x1p-149L) errno = ERANGE;
    return (float)r;
}

/* Gamma in long double: Stirling's series from 10 up, the recurrence
 * Gamma(x) = Gamma(x + n) / (x (x+1) ... (x+n-1)) below it, factorials
 * exact for integers, the reflection formula below 1/2. */
#define PI_L 3.1415926535897932384626433832795029L
#define LN_SQRT_2PI 0.9189385332046727417803297364056176L
#define STIRLING_FROM 10.0L

/* log Gamma(x) for x >= 10: Stirling's series to its eighth term (the
 * Bernoulli numbers' B2k / (2k (2k-1)), below 1e-20 there). */
static long double lgamma_stirling(long double x)
{
    long double z = 1 / x, z2 = z * z;
    long double series = z * (1.0L / 12 - z2 * (1.0L / 360 - z2 * (1.0L / 1260 - z2 * (1.0L / 1680
                         - z2 * (1.0L / 1188 - z2 * (691.0L / 360360 - z2 * (1.0L / 156 - z2 * (3617.0L / 122400))))))));
    return (x - 0.5L) * logl(x) - x + LN_SQRT_2PI + series;
}

/* Gamma(x) for x > 0, finite. */
static long double tgamma_pos(long double x)
{
    if (x >= STIRLING_FROM) return expl(lgamma_stirling(x));
    long double prod = 1, y = x;
    while (y < STIRLING_FROM) { prod *= y; y += 1; }
    return expl(lgamma_stirling(y)) / prod;
}

/* log Gamma(x) for x > 0. */
static long double lgamma_pos(long double x)
{
    if (x >= STIRLING_FROM) return lgamma_stirling(x);
    return logl(tgamma_pos(x));
}

static int is_nonpositive_integer(long double x) { return x <= 0 && x == truncl(x); }

/* log Gamma(1 + z) for |z| <= 1/4: -gamma z + sum (-1)^k zeta(k)/k z^k, its
 * coefficients (-1)^k zeta(k)/k for k = 2 ... 41 (zeta from the
 * Euler-Maclaurin sum, to 30 digits). Near Gamma's zeros at 1 and 2 a
 * logarithm of Gamma would lose the result's relative precision. */
#define EULER_GAMMA 0.5772156649015328606065120900824024L
#define NEAR_ONE 0.25L
static const long double LGAMMA1P[40] = {
    8.224670334241132182362075833230e-1L,
    -4.006856343865314284665793871705e-1L,
    2.705808084277845478790009241353e-1L,
    -2.073855510286739852662730972914e-1L,
    1.695571769974081899524196549652e-1L,
    -1.440498967688461181199710785500e-1L,
    1.255096695247430424223356548136e-1L,
    -1.113342658695646904908725299147e-1L,
    1.000994575127818085337145958900e-1L,
    -9.095401714582904223260929841150e-2L,
    8.335384054610900402488649983731e-2L,
    -7.693251641135219147282706434818e-2L,
    7.143294629536133605923275322180e-2L,
    -6.666870588242046803290344856738e-2L,
    6.250095514121304074198328571798e-2L,
    -5.882397865868458233895727060550e-2L,
    5.555576762740361110221424786915e-2L,
    -5.263167937961666073362766615567e-2L,
    5.000004769810169363980565760193e-2L,
    -4.761907033014222799078395793903e-2L,
    4.545455629320466944240863652946e-2L,
    -4.347826605304025936135100294734e-2L,
    4.166666915034121046914498385168e-2L,
    -4.000000119214014058609120744255e-2L,
    3.846153903467518570634773979456e-2L,
    -3.703703731298932554946035155485e-2L,
    3.571428584733335802815918052926e-2L,
    -3.448275868491930081079479332427e-2L,
    3.333333336437758108065560609573e-2L,
    -3.225806453115041633881865829997e-2L,
    3.125000000727597448023907966250e-2L,
    -3.030303030655804550687894538665e-2L,
    2.941176470759434473173608849684e-2L,
    -2.857142857226011001271345705341e-2L,
    2.777777777818199783030672178433e-2L,
    -2.702702702722367459013668867607e-2L,
    2.631578947377994683019417503132e-2L,
    -2.564102564107228178590530938327e-2L,
    2.500000000002273736960065972321e-2L,
    -2.439024390245011578971473696104e-2L
};

static long double lgamma1p(long double z)
{
    long double sum = 0, zk = z * z;
    for (int k = 0; k < 40; k++) { sum += LGAMMA1P[k] * zk; zk *= z; }
    return sum - EULER_GAMMA * z;
}

/* sin(pi x), x reduced by its nearest integer first (exactly), so an x
 * near an integer keeps its result's precision. */
static long double sin_pi(long double x)
{
    long double n = rintl(x), r = x - n;
    long double s = sinl(PI_L * r);
    return fmodl(n, 2.0L) != 0 ? -s : s;
}

long double lgammal(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return __builtin_infl();
    if (is_nonpositive_integer(x)) { errno = ERANGE; return __builtin_infl(); }
    if (x == 1 || x == 2) return 0.0L;
    if (fabsl(x - 1) <= NEAR_ONE) return lgamma1p(x - 1);
    if (fabsl(x - 2) <= NEAR_ONE) return lgamma1p(x - 2) + log1pl(x - 2);
    long double r = x < 0.5L ? logl(PI_L / fabsl(sin_pi(x))) - lgamma_pos(1 - x) : lgamma_pos(x);
    if (isinf(r)) errno = ERANGE;
    return r;
}

long double tgammal(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) { if (x < 0) { errno = EDOM; return __builtin_nanl(""); } return x; }
    if (x == 0) { errno = ERANGE; return copysignl(__builtin_infl(), x); }
    if (is_nonpositive_integer(x)) { errno = EDOM; return __builtin_nanl(""); }
    if (x > 1755.5L) { errno = ERANGE; return __builtin_infl(); }
    if (x == truncl(x) && x <= 27) {               /* (x-1)!, exact this far */
        long double f = 1;
        for (int i = 2; i < (int)x; i++) f *= i;
        return f;
    }
    return in_range(x < 0.5L ? PI_L / (sin_pi(x) * tgamma_pos(1 - x)) : tgamma_pos(x));
}

double lgamma(double x)
{
    return __libc_narrow(lgammal(x));
}
float lgammaf(float x) { return narrowf(lgamma(x)); }

double tgamma(double x)
{
    if (x > 171.7 && !isinf(x)) { errno = ERANGE; return __builtin_inf(); }
    return __libc_narrow(tgammal(x));
}
float tgammaf(float x)
{
    long double r = tgammal(x);
    float f = (float)r;
    if ((isinf(f) && !isinf(r)) || (f == 0 && r != 0)) errno = ERANGE;
    return f;
}

/* nan(): a quiet NaN (the string's payload is not kept). */
double nan(const char *tag) { (void)tag; return __builtin_nan(""); }
float nanf(const char *tag) { (void)tag; return __builtin_nanf(""); }
long double nanl(const char *tag) { (void)tag; return __builtin_nanl(""); }
