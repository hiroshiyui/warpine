/* SPDX-License-Identifier: GPL-3.0-or-later */
/* strtod.c - Warpine's small C runtime (ADR-0100): strtod, strtof,
 * strtold, atof.
 *
 * Correctly rounded, like dtoa.c in the other direction: the decimal
 * digits form a big integer D and the value is D * 10^E exactly. For
 * E >= 0 the product is computed; for E < 0 the quotient D / 10^-E is
 * taken with enough bits, and its remainder decides the rounding. The
 * result is rounded once, ties to even, to the type's precision (float,
 * double, or the x87's 80-bit long double: a 64-bit mantissa with its
 * integer bit; ADR-0100 addendum 2026-12-11), and assembled from its
 * bits. Hexadecimal input (0x1.8p3), inf, infinity and nan are read too. */
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <math.h>
#include "libc_internal.h"

/* Room for the largest numbers: 800 digits whose value is at least
 * long double's 10^-4955 put the divisor at 10^5755 (19118 bits) at most,
 * and the dividend is shifted to 67 bits more than that (code review
 * 2026-12-03: 96 words cut 600-digit inputs short; double needed 128). */
#define WORDS 640
#define MAX_DIGITS 800

/* A binary floating-point format: its precision (the integer bit
 * counted), its normal exponents, and the decimal exponents past which a
 * value is surely infinite or zero. */
typedef struct { int mant_bits, min_exp2, max_exp2, max10, min10; } fpfmt;
static const fpfmt FLT_FMT  = { 24, -126, 127, 40, -47 };
static const fpfmt DBL_FMT  = { 53, -1022, 1023, 310, -330 };
static const fpfmt LDBL_FMT = { 64, -16382, 16383, 4934, -4955 };

/* A rounded value: its mantissa (mant_bits wide when normal, else in
 * units of the smallest subnormal) and the exponent of its leading bit. */
typedef struct { int negative, inf, nan, normal; uint64_t mant; int e2; } fpval;

typedef struct { uint32_t w[WORDS]; int n; } big;

static void big_set(big *b, uint32_t v) { memset(b, 0, sizeof *b); b->w[0] = v; b->n = v ? 1 : 0; }

static void big_mul_add(big *b, uint32_t m, uint32_t a)
{
    uint64_t carry = a;
    for (int i = 0; i < b->n; i++) {
        uint64_t t = (uint64_t)b->w[i] * m + carry;
        b->w[i] = (uint32_t)t;
        carry = t >> 32;
    }
    if (carry && b->n < WORDS) b->w[b->n++] = (uint32_t)carry;
}

static int big_bits(const big *b)
{
    if (b->n == 0) return 0;
    return (b->n - 1) * 32 + (32 - __builtin_clz(b->w[b->n - 1]));
}

static int big_bit(const big *b, int i) { return i >= 0 && i / 32 < b->n && (b->w[i / 32] >> (i % 32)) & 1; }

static int big_any_below(const big *b, int i)
{
    for (int k = 0; k < i && k / 32 < b->n; k++)
        if (big_bit(b, k)) return 1;
    return 0;
}

static void big_shl(big *b, int s)
{
    if (s <= 0 || b->n == 0) return;
    int words = s / 32, bits = s % 32;
    int n = b->n + words + 1;
    if (n > WORDS) n = WORDS;
    for (int i = n - 1; i >= 0; i--) {
        uint32_t hi = (i - words >= 0 && i - words < b->n) ? b->w[i - words] : 0;
        uint32_t lo = (i - words - 1 >= 0 && i - words - 1 < b->n) ? b->w[i - words - 1] : 0;
        b->w[i] = bits ? (hi << bits) | (lo >> (32 - bits)) : hi;
    }
    b->n = n;
    while (b->n && !b->w[b->n - 1]) b->n--;
}

static int big_cmp(const big *a, const big *b)
{
    if (a->n != b->n) return a->n < b->n ? -1 : 1;
    for (int i = a->n - 1; i >= 0; i--)
        if (a->w[i] != b->w[i]) return a->w[i] < b->w[i] ? -1 : 1;
    return 0;
}

static void big_sub(big *a, const big *b)
{
    int64_t borrow = 0;
    for (int i = 0; i < a->n; i++) {
        int64_t t = (int64_t)a->w[i] - (i < b->n ? b->w[i] : 0) - borrow;
        borrow = t < 0;
        a->w[i] = (uint32_t)(t + (borrow ? (1LL << 32) : 0));
    }
    while (a->n && !a->w[a->n - 1]) a->n--;
}

/* q = a / d (q fits 64 bits here), a becomes the remainder; `t` is
 * scratch room. */
static uint64_t big_div(big *a, const big *d, big *t)
{
    int shift = big_bits(a) - big_bits(d);
    uint64_t q = 0;
    if (shift < 0) return 0;
    *t = *d;
    big_shl(t, shift);
    for (; shift >= 0; shift--) {
        q <<= 1;
        if (big_cmp(a, t) >= 0) { big_sub(a, t); q |= 1; }
        /* t >>= 1 */
        for (int i = 0; i < t->n; i++) t->w[i] = (t->w[i] >> 1) | (i + 1 < t->n ? t->w[i + 1] << 31 : 0);
        while (t->n && !t->w[t->n - 1]) t->n--;
    }
    return q;
}

/* m * 2^k (m a big integer) rounded to format f, ties to even;
 * `sticky`: the exact value is a little more than that. */
static fpval round_to(const big *m, int k, int sticky, int negative, const fpfmt *f)
{
    fpval v = { negative, 0, 0, 0, 0, 0 };
    int len = big_bits(m);
    if (len == 0) return v;
    int e2 = len - 1 + k;                         /* exponent of the leading bit */
    if (e2 > f->max_exp2) { errno = ERANGE; v.inf = 1; return v; }
    int p = f->mant_bits;
    if (e2 < f->min_exp2) p -= f->min_exp2 - e2;
    if (p < 0) { errno = ERANGE; return v; }
    uint64_t mant = 0;
    for (int i = 0; i < p; i++) mant = (mant << 1) | (uint64_t)big_bit(m, len - 1 - i);
    int half = big_bit(m, len - 1 - p);
    sticky |= big_any_below(m, len - 1 - p);
    int up = half && (sticky || (mant & 1));
    if (e2 >= f->min_exp2) {
        if (up) {
            mant++;
            /* A carry out of the mantissa (2^64 wraps to 0 for long double). */
            if (f->mant_bits == 64 ? mant == 0 : (mant >> f->mant_bits) != 0) {
                mant = 1ULL << (f->mant_bits - 1);
                e2++;
            }
        }
        if (e2 > f->max_exp2) { errno = ERANGE; v.inf = 1; return v; }
        v.normal = 1;
        v.mant = mant;
        v.e2 = e2;
        return v;
    }
    /* Fewer digits than the type has, and some of the number's lost. */
    if (half || sticky) errno = ERANGE;
    mant += (uint64_t)up;
    if (mant >> (f->mant_bits - 1)) {             /* rounded up to the smallest normal */
        v.normal = 1;
        v.e2 = f->min_exp2;
    }
    v.mant = mant;
    return v;
}

static double to_double(fpval v)
{
    uint64_t b = v.negative ? 1ULL << 63 : 0;
    if (v.nan) return v.negative ? -__builtin_nan("") : __builtin_nan("");
    if (v.inf) b |= 0x7FF0000000000000ULL;
    else if (!v.normal) b |= v.mant;
    else b |= ((uint64_t)(v.e2 + 1023) << 52) | (v.mant & ((1ULL << 52) - 1));
    double d;
    memcpy(&d, &b, sizeof d);
    return d;
}

static float to_float(fpval v)
{
    uint32_t b = v.negative ? 1U << 31 : 0;
    if (v.nan) return v.negative ? -__builtin_nanf("") : __builtin_nanf("");
    if (v.inf) b |= 0x7F800000U;
    else if (!v.normal) b |= (uint32_t)v.mant;
    else b |= ((uint32_t)(v.e2 + 127) << 23) | ((uint32_t)v.mant & ((1U << 23) - 1));
    float f;
    memcpy(&f, &b, sizeof f);
    return f;
}

/* The x87's 80-bit format: the mantissa with its integer bit, then the
 * sign and a 15-bit exponent (0 for subnormals, 0x7FFF for infinity). */
static long double to_long_double(fpval v)
{
    if (v.nan) return v.negative ? -__builtin_nanl("") : __builtin_nanl("");
    uint64_t mant = v.inf ? 1ULL << 63 : v.mant;
    uint16_t se = v.inf ? 0x7FFF : v.normal ? (uint16_t)(v.e2 + 16383) : 0;
    if (v.negative) se |= 0x8000;
    unsigned char bytes[sizeof(long double)];
    memset(bytes, 0, sizeof bytes);
    memcpy(bytes, &mant, 8);
    memcpy(bytes + 8, &se, 2);
    long double r;
    memcpy(&r, bytes, sizeof r);
    return r;
}

static int match_word(const char *s, const char *word)
{
    size_t n = strlen(word);
    for (size_t i = 0; i < n; i++)
        if (tolower((unsigned char)s[i]) != word[i]) return 0;
    return 1;
}

static int hex_digit(int c)
{
    if (isdigit(c)) return c - '0';
    if (isxdigit(c)) return tolower(c) - 'a' + 10;
    return -1;
}

/* Read a number in format f (strtod's syntax). */
static fpval convert_in(const char *s, char **end, const fpfmt *f, big *work)
{
    big *m = &work[0], *d = &work[1], *qb = &work[2], *t = &work[3];
    const char point = __libc_point();
    fpval special = { 0, 0, 0, 0, 0, 0 };
    const char *p = s;
    while (isspace((unsigned char)*p)) p++;
    int negative = 0;
    if (*p == '+' || *p == '-') negative = (*p++ == '-');

    special.negative = negative;
    if (match_word(p, "infinity") || match_word(p, "inf")) {
        if (end) *end = (char *)p + (match_word(p, "infinity") ? 8 : 3);
        special.inf = 1;
        return special;
    }
    if (match_word(p, "nan")) {
        p += 3;
        if (*p == '(') { const char *q = p + 1; while (isalnum((unsigned char)*q) || *q == '_') q++; if (*q == ')') p = q + 1; }
        if (end) *end = (char *)p;
        special.nan = 1;
        return special;
    }

    big_set(m, 0);
    int sticky = 0, any = 0;
    if (p[0] == '0' && (p[1] == 'x' || p[1] == 'X') && (hex_digit((unsigned char)p[2]) >= 0
        || (p[2] == point && hex_digit((unsigned char)p[3]) >= 0))) {
        p += 2;
        int k = 0, seen_point = 0, digits = 0;
        for (;; p++) {
            int d = hex_digit((unsigned char)*p);
            if (*p == point && !seen_point) { seen_point = 1; continue; }
            if (d < 0) break;
            any = 1;
            if (digits < (WORDS - 4) * 8) {
                big_mul_add(m, 16, (uint32_t)d);
                if (m->n) digits++;
                if (seen_point) k -= 4;
            } else {
                sticky |= d != 0;
                if (!seen_point) k += 4;
            }
        }
        if (*p == 'p' || *p == 'P') {
            const char *q = p + 1;
            int eneg = 0;
            if (*q == '+' || *q == '-') eneg = (*q++ == '-');
            if (isdigit((unsigned char)*q)) {
                long e = 0;
                while (isdigit((unsigned char)*q)) { if (e < 100000) e = e * 10 + (*q - '0'); q++; }
                k += (int)(eneg ? -e : e);
                p = q;
            }
        }
        if (end) *end = (char *)p;
        return round_to(m, k, sticky, negative, f);
    }

    int digits = 0, exp10 = 0, seen_point = 0;
    for (;; p++) {
        if (*p == point && !seen_point) { seen_point = 1; continue; }
        if (!isdigit((unsigned char)*p)) break;
        any = 1;
        int d = *p - '0';
        if (digits < MAX_DIGITS) {
            if (d || m->n) { big_mul_add(m, 10, (uint32_t)d); if (m->n) digits++; }
            if (seen_point) exp10--;
        } else {
            sticky |= d != 0;
            if (!seen_point) exp10++;
        }
    }
    if (!any) {
        if (end) *end = (char *)s;
        special.negative = 0;
        return special;
    }
    if (*p == 'e' || *p == 'E') {
        const char *q = p + 1;
        int eneg = 0;
        if (*q == '+' || *q == '-') eneg = (*q++ == '-');
        if (isdigit((unsigned char)*q)) {
            long e = 0;
            while (isdigit((unsigned char)*q)) { if (e < 100000) e = e * 10 + (*q - '0'); q++; }
            exp10 += (int)(eneg ? -e : e);
            p = q;
        }
    }
    if (end) *end = (char *)p;
    if (m->n == 0) return special;                 /* a zero, its sign kept */

    /* Far outside the format's range: no arithmetic needed. */
    if (digits + exp10 > f->max10) { errno = ERANGE; special.inf = 1; return special; }
    if (digits + exp10 < f->min10) { errno = ERANGE; return special; }

    if (exp10 >= 0) {
        for (int i = 0; i < exp10; i++) big_mul_add(m, 10, 0);
        return round_to(m, 0, sticky, negative, f);
    }
    big_set(d, 1);
    for (int i = 0; i < -exp10; i++) big_mul_add(d, 10, 0);
    /* The quotient with mant_bits + 3 or + 4 significant bits, value =
     * q * 2^-s2: in two steps, as big_div gives at most 64 bits at a time
     * (long double needs 67). First 8 bits fewer, shifting the dividend
     * up or (when it is far longer) the divisor; then the remainder,
     * shifted by 8, gives the last 8 bits. */
    int s2 = f->mant_bits + 3 + big_bits(d) - big_bits(m);
    int sa = s2 - 8;
    if (sa >= 0) big_shl(m, sa);
    else big_shl(d, -sa);
    uint64_t q1 = big_div(m, d, t);
    big_shl(m, 8);
    uint64_t q2 = big_div(m, d, t);
    sticky |= m->n != 0;
    big_set(qb, (uint32_t)q1);
    qb->w[1] = (uint32_t)(q1 >> 32);
    qb->n = qb->w[1] ? 2 : (qb->w[0] ? 1 : 0);
    big_shl(qb, 8);
    if (qb->n == 0 && q2) qb->n = 1;
    qb->w[0] |= (uint32_t)q2;
    return round_to(qb, -s2, sticky, negative, f);
}

/* Read a number in format f: its big integers (2.5 KB each, for long
 * double's range) on the heap, so a thread's small stack holds it. */
static fpval convert(const char *s, char **end, const fpfmt *f)
{
    big *work = malloc(4 * sizeof(big));
    if (!work) {
        fpval zero = { 0, 0, 0, 0, 0, 0 };
        errno = ENOMEM;
        if (end) *end = (char *)s;
        return zero;
    }
    fpval v = convert_in(s, end, f, work);
    free(work);
    return v;
}

double strtod(const char *s, char **end) { return to_double(convert(s, end, &DBL_FMT)); }
float strtof(const char *s, char **end) { return to_float(convert(s, end, &FLT_FMT)); }
long double strtold(const char *s, char **end) { return to_long_double(convert(s, end, &LDBL_FMT)); }

double atof(const char *s) { return strtod(s, NULL); }

/* ── fma: x * y + z rounded once (C99 7.12.13.1) ────────────────────── */

/* A finite value as m * 2^e (m at most 64 bits), and its sign. */
typedef struct { uint64_t m; int e; int negative; } parts;

static parts parts_of_double(double x)
{
    uint64_t b;
    memcpy(&b, &x, sizeof b);
    parts p = { b & ((1ULL << 52) - 1), 0, (int)(b >> 63) };
    int field = (int)((b >> 52) & 0x7FF);
    if (field == 0) p.e = -1074;
    else { p.m |= 1ULL << 52; p.e = field - 1075; }
    return p;
}

static parts parts_of_float(float x)
{
    uint32_t b;
    memcpy(&b, &x, sizeof b);
    parts p = { b & 0x7FFFFFU, 0, (int)(b >> 31) };
    int field = (int)((b >> 23) & 0xFF);
    if (field == 0) p.e = -149;
    else { p.m |= 1ULL << 23; p.e = field - 150; }
    return p;
}

/* The x87's 80-bit format: the mantissa carries its integer bit. */
static parts parts_of_long_double(long double x)
{
    unsigned char bytes[sizeof(long double)];
    memcpy(bytes, &x, sizeof bytes);
    uint64_t mant;
    uint16_t se;
    memcpy(&mant, bytes, 8);
    memcpy(&se, bytes + 8, 2);
    parts p = { mant, 0, se >> 15 };
    int field = se & 0x7FFF;
    p.e = (field == 0 ? 1 : field) - 16383 - 63;
    return p;
}

static void big_trim(big *b) { while (b->n && !b->w[b->n - 1]) b->n--; }

static void big_from_u64(big *b, uint64_t v)
{
    big_set(b, (uint32_t)v);
    b->w[1] = (uint32_t)(v >> 32);
    b->n = 2;
    big_trim(b);
}

/* a += b. */
static void big_add(big *a, const big *b)
{
    uint64_t carry = 0;
    int n = a->n > b->n ? a->n : b->n;
    for (int i = 0; i < n; i++) {
        uint64_t t = (uint64_t)(i < a->n ? a->w[i] : 0) + (i < b->n ? b->w[i] : 0) + carry;
        a->w[i] = (uint32_t)t;
        carry = t >> 32;
    }
    a->n = n;
    if (carry && a->n < WORDS) a->w[a->n++] = (uint32_t)carry;
}

/* r = a * v (`t` scratch). */
static void big_mul_u64(big *r, const big *a, uint64_t v, big *t)
{
    *r = *a;
    big_mul_add(r, (uint32_t)v, 0);
    big_trim(r);
    *t = *a;
    big_mul_add(t, (uint32_t)(v >> 32), 0);
    big_trim(t);
    big_shl(t, 32);
    big_add(r, t);
}

/* x * y + z, all finite and x * y nonzero, rounded once to format f;
 * `z` NULL for a zero z. The product is exact (128 bits at most); z is
 * aligned to it exactly, but for a z wholly below what can change the
 * rounding (or a product wholly below z's), which becomes a sticky bit
 * there: the same rounding, in a bounded number of bits. */
static fpval fma_round(parts x, parts y, const parts *z, const fpfmt *f)
{
    fpval none = { 0, 0, 0, 0, 0, 0 };
    big *w = malloc(5 * sizeof(big));
    if (!w) { errno = ENOMEM; return none; }
    big *p = &w[0], *c = &w[1], *a = &w[2], *t = &w[3];
    big_from_u64(a, x.m);
    big_mul_u64(p, a, y.m, t);
    int pe = x.e + y.e, pneg = x.negative ^ y.negative;
    fpval v;
    if (!z) {
        v = round_to(p, pe, 0, pneg, f);
        free(w);
        return v;
    }
    big_from_u64(c, z->m);
    int ce = z->e;
    int ptop = pe + big_bits(p), ctop = ce + big_bits(c);
    int plow = ptop - (f->mant_bits + 3) < pe ? ptop - (f->mant_bits + 3) : pe;
    int clow = ctop - (f->mant_bits + 3) < ce ? ctop - (f->mant_bits + 3) : ce;
    if (ctop < plow - 1) { big_set(c, 1); ce = plow - 2; }
    else if (ptop < clow - 1) { big_set(p, 1); pe = clow - 2; }
    int e = pe < ce ? pe : ce;
    big_shl(p, pe - e);
    big_shl(c, ce - e);
    int neg;
    if (pneg == z->negative) {
        big_add(p, c);
        neg = pneg;
    } else {
        int cmp = big_cmp(p, c);
        if (cmp == 0) { free(w); return none; }   /* an exact zero: +0 */
        if (cmp > 0) { big_sub(p, c); neg = pneg; }
        else { big_sub(c, p); *p = *c; neg = z->negative; }
    }
    v = round_to(p, e, 0, neg, f);
    free(w);
    return v;
}

double fma(double x, double y, double z)
{
    if (isnan(x) || isnan(y) || isnan(z)) return x + y + z;
    if (isinf(x) || isinf(y)) {
        if (x == 0 || y == 0) { errno = EDOM; return __builtin_nan(""); }
        double p = (signbit(x) != signbit(y)) ? -__builtin_inf() : __builtin_inf();
        if (isinf(z) && signbit(z) != signbit(p)) { errno = EDOM; return __builtin_nan(""); }
        return p;
    }
    if (isinf(z)) return z;
    if (x == 0 || y == 0) return x * y + z;    /* a zero product: exact */
    parts pz = parts_of_double(z);
    return to_double(fma_round(parts_of_double(x), parts_of_double(y), z == 0 ? NULL : &pz, &DBL_FMT));
}

float fmaf(float x, float y, float z)
{
    if (isnan(x) || isnan(y) || isnan(z)) return x + y + z;
    if (isinf(x) || isinf(y)) {
        if (x == 0 || y == 0) { errno = EDOM; return __builtin_nanf(""); }
        float p = (signbit(x) != signbit(y)) ? -__builtin_inff() : __builtin_inff();
        if (isinf(z) && signbit(z) != signbit(p)) { errno = EDOM; return __builtin_nanf(""); }
        return p;
    }
    if (isinf(z)) return z;
    if (x == 0 || y == 0) return x * y + z;
    parts pz = parts_of_float(z);
    return to_float(fma_round(parts_of_float(x), parts_of_float(y), z == 0 ? NULL : &pz, &FLT_FMT));
}

long double fmal(long double x, long double y, long double z)
{
    if (isnan(x) || isnan(y) || isnan(z)) return x + y + z;
    if (isinf(x) || isinf(y)) {
        if (x == 0 || y == 0) { errno = EDOM; return __builtin_nanl(""); }
        long double p = (signbit(x) != signbit(y)) ? -__builtin_infl() : __builtin_infl();
        if (isinf(z) && signbit(z) != signbit(p)) { errno = EDOM; return __builtin_nanl(""); }
        return p;
    }
    if (isinf(z)) return z;
    if (x == 0 || y == 0) return x * y + z;
    parts pz = parts_of_long_double(z);
    return to_long_double(fma_round(parts_of_long_double(x), parts_of_long_double(y), z == 0 ? NULL : &pz, &LDBL_FMT));
}
