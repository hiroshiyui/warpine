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
long double rintl(long double x)  { return isinf(x) ? x : round_mode(x, FPU_RC_NEAREST); }
long double nearbyintl(long double x) { return rintl(x); }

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
    if (isinf(r) && !isinf(x)) errno = ERANGE;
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

long double exp2l(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return x > 0 ? x : 0.0L;
    if (x > 16384.0L) { errno = ERANGE; return HUGE_VALL; }
    if (x < -16446.0L) { errno = ERANGE; return 0.0L; }
    return exp2_x87(x);
}

long double expl(long double x)
{
    if (isnan(x)) return x;
    if (isinf(x)) return x > 0 ? x : 0.0L;
    if (x > EXPL_OVERFLOW) { errno = ERANGE; return HUGE_VALL; }
    if (x < EXPL_UNDERFLOW) { errno = ERANGE; return 0.0L; }
    return exp2_x87(x * LOG2E_L);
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
    return expl(x) - 1.0L;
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
    int negate = 0;
    if (x < 0) {
        if (!is_integer_l(y)) { errno = EDOM; return NAN; }
        negate = is_odd_integer_l(y);
        x = -x;
    }
    if (isinf(x)) { long double r = y > 0 ? HUGE_VALL : 0.0L; return negate ? -r : r; }
    long double l = log2_x87(x) * y, r;
    if (l > POWL_LIMIT) { errno = ERANGE; r = HUGE_VALL; }
    else if (l < -POWL_LIMIT) { errno = ERANGE; r = 0.0L; }
    else r = exp2_x87(l);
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
    return ax * sqrtl(1 + q * q);
}

long double fminl(long double x, long double y) { return isnan(x) ? y : isnan(y) ? x : x < y ? x : y; }
long double fmaxl(long double x, long double y) { return isnan(x) ? y : isnan(y) ? x : x > y ? x : y; }
long double fdiml(long double x, long double y) { return isnan(x) || isnan(y) ? NAN : x > y ? x - y : 0.0L; }

long lrintl(long double x) { return (long)rintl(x); }
long long llrintl(long double x) { return (long long)rintl(x); }
long lroundl(long double x) { return (long)roundl(x); }
long long llroundl(long double x) { return (long long)roundl(x); }

/* ── double: what math.c does not have ──────────────────────────────── */

double copysign(double x, double y) { return __builtin_copysign(x, y); }
double rint(double x) { return (double)rintl(x); }
double nearbyint(double x) { return (double)rintl(x); }
long lrint(double x) { return (long)rintl(x); }
long long llrint(double x) { return (long long)rintl(x); }
long lround(double x) { return (long)round(x); }
long long llround(double x) { return (long long)round(x); }
double fmin(double x, double y) { return (double)fminl(x, y); }
double fmax(double x, double y) { return (double)fmaxl(x, y); }
double fdim(double x, double y) { return (double)fdiml(x, y); }
double scalbn(double x, int n) { return ldexp(x, n); }
double scalbln(double x, long n) { return ldexp(x, n > 100000 ? 100000 : n < -100000 ? -100000 : (int)n); }
double remainder(double x, double y) { return (double)remainderl(x, y); }
double logb(double x) { return (double)logbl(x); }
int ilogb(double x) { return ilogbl(x); }

/* A long double result narrowed to double, a range error when it no
 * longer fits. */
static double narrow(long double r)
{
    double d = (double)r;
    if (isinf(d) && !isinf(r)) errno = ERANGE;
    return d;
}

double exp2(double x) { return narrow(exp2l(x)); }
double expm1(double x) { return narrow(expm1l(x)); }
double log1p(double x) { return (double)log1pl(x); }
double cbrt(double x) { return (double)cbrtl(x); }
double asinh(double x) { return (double)asinhl(x); }
double acosh(double x) { return (double)acoshl(x); }
double atanh(double x) { return (double)atanhl(x); }

/* ── float: each its double function, rounded ───────────────────────── */

static float narrowf(double r)
{
    float f = (float)r;
    if (isinf(f) && !isinf(r)) errno = ERANGE;
    return f;
}

#define FLOAT1(name) float name##f(float x) { return narrowf(name(x)); }
#define FLOAT2(name) float name##f(float x, float y) { return narrowf(name(x, y)); }

FLOAT1(sqrt) FLOAT1(floor) FLOAT1(ceil) FLOAT1(trunc) FLOAT1(round) FLOAT1(rint) FLOAT1(nearbyint)
FLOAT1(exp) FLOAT1(exp2) FLOAT1(expm1) FLOAT1(log) FLOAT1(log2) FLOAT1(log10) FLOAT1(log1p) FLOAT1(logb) FLOAT1(cbrt)
FLOAT1(sin) FLOAT1(cos) FLOAT1(tan) FLOAT1(asin) FLOAT1(acos) FLOAT1(atan)
FLOAT1(sinh) FLOAT1(cosh) FLOAT1(tanh) FLOAT1(asinh) FLOAT1(acosh) FLOAT1(atanh)
FLOAT2(fmod) FLOAT2(remainder) FLOAT2(pow) FLOAT2(atan2) FLOAT2(hypot) FLOAT2(fmin) FLOAT2(fmax) FLOAT2(fdim)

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
