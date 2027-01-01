/* SPDX-License-Identifier: GPL-3.0-or-later */
/* time.c - Warpine's small C runtime (ADR-0101): <time.h> on
 * DosGetDateTime and DosQuerySysInfo(QSV_MS_COUNT). The calendar is the
 * proleptic Gregorian one, computed from day counts (no tables). */
#define INCL_DOSDATETIME
#include <os2.h>
#include <time.h>
#include <string.h>
#include <stdio.h>
#include <limits.h>
#include <errno.h>
#include "libc_internal.h"

#define SECS_PER_DAY 86400LL

/* Days from 1970-01-01 to y-m-d (m 1..12). */
static long long days_from_civil(long long y, unsigned m, unsigned d)
{
    y -= m <= 2;
    long long era = (y >= 0 ? y : y - 399) / 400;
    unsigned yoe = (unsigned)(y - era * 400);
    unsigned doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    unsigned doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + (long long)doe - 719468;
}

static int is_leap(long long y) { return (y % 4 == 0 && y % 100 != 0) || y % 400 == 0; }

/* The local time's offset east of UTC, in seconds, from DATETIME. */
static long long local_offset(void)
{
    DATETIME dt;
    if (DosGetDateTime(&dt) != NO_ERROR || dt.timezone == -1) return 0;
    return -(long long)dt.timezone * 60;
}

/* DATETIME's moment in seconds since 1970 UTC. */
static time_t utc_of(const DATETIME *dt)
{
    time_t now = days_from_civil(dt->year, dt->month, dt->day) * SECS_PER_DAY
               + dt->hours * 3600LL + dt->minutes * 60LL + dt->seconds;
    if (dt->timezone != -1) now += dt->timezone * 60LL;      /* local -> UTC */
    return now;
}

time_t time(time_t *t)
{
    DATETIME dt;
    time_t now = DosGetDateTime(&dt) == NO_ERROR ? utc_of(&dt) : -1;
    if (t) *t = now;
    return now;
}

/* C11 7.27.2.5: the time in seconds and nanoseconds (DATETIME has
 * hundredths of a second); only TIME_UTC. */
int timespec_get(struct timespec *ts, int base)
{
    DATETIME dt;
    if (base != TIME_UTC || DosGetDateTime(&dt) != NO_ERROR) return 0;
    ts->tv_sec = utc_of(&dt);
    ts->tv_nsec = dt.hundredths * 10000000L;
    return base;
}

double difftime(time_t end, time_t start) { return (double)(end - start); }

/* NULL and EOVERFLOW for a year that tm_year cannot hold. */
struct tm *gmtime_r(const time_t *t, struct tm *out)
{
    long long s = *t;
    long long days = s / SECS_PER_DAY, rem = s % SECS_PER_DAY;
    if (rem < 0) { rem += SECS_PER_DAY; days--; }
    /* civil_from_days */
    long long z = days + 719468;
    long long era = (z >= 0 ? z : z - 146096) / 146097;
    unsigned doe = (unsigned)(z - era * 146097);
    unsigned yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    long long y = (long long)yoe + era * 400;
    unsigned doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    unsigned mp = (5 * doy + 2) / 153;
    unsigned d = doy - (153 * mp + 2) / 5 + 1;
    unsigned m = mp < 10 ? mp + 3 : mp - 9;
    y += m <= 2;
    if (y - 1900 > INT_MAX || y - 1900 < INT_MIN) { errno = EOVERFLOW; return NULL; }
    out->tm_hour = (int)(rem / 3600);
    out->tm_min = (int)(rem % 3600 / 60);
    out->tm_sec = (int)(rem % 60);
    out->tm_wday = (int)(((days % 7) + 11) % 7);               /* 1970-01-01 was a Thursday */
    out->tm_year = (int)(y - 1900);
    out->tm_mon = (int)m - 1;
    out->tm_mday = (int)d;
    out->tm_yday = (int)(days - days_from_civil(y, 1, 1));
    out->tm_isdst = 0;
    return out;
}

struct tm *localtime_r(const time_t *t, struct tm *out)
{
    time_t local;
    if (__builtin_add_overflow(*t, local_offset(), &local)) { errno = EOVERFLOW; return NULL; }
    return gmtime_r(&local, out);
}

struct tm *gmtime(const time_t *t)
{
    static struct tm result;
    return gmtime_r(t, &result);
}

struct tm *localtime(const time_t *t)
{
    static struct tm result;
    return localtime_r(t, &result);
}

/* Normalises the fields and gives local time's time_t; -1 and EOVERFLOW,
 * with the fields as they were, for a year tm_year cannot hold. */
time_t mktime(struct tm *tm)
{
    long long year = tm->tm_year + 1900LL + tm->tm_mon / 12;
    int mon = tm->tm_mon % 12;
    if (mon < 0) { mon += 12; year--; }
    long long s = days_from_civil(year, (unsigned)mon + 1, 1) * SECS_PER_DAY
                + (tm->tm_mday - 1LL) * SECS_PER_DAY + tm->tm_hour * 3600LL + tm->tm_min * 60LL + tm->tm_sec;
    time_t t = s - local_offset();
    return localtime_r(&t, tm) ? t : -1;
}

clock_t clock(void)
{
    ULONG ms = 0;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof ms);
    return ms;
}

static const char *const day_names[] = { "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday",
                                         "Saturday" };
static const char *const month_names[] = { "January", "February", "March", "April", "May", "June", "July",
                                           "August", "September", "October", "November", "December" };

/* C99 7.23.3.1: "Sun Sep 16 01:03:52 1973\n", in a buffer of the
 * runtime's own. */
char *asctime(const struct tm *tm)
{
    static char out[96];   /* for the largest int in each field */
    snprintf(out, sizeof out, "%.3s %.3s%3d %.2d:%.2d:%.2d %lld\n", day_names[(unsigned)tm->tm_wday % 7],
             month_names[(unsigned)tm->tm_mon % 12], tm->tm_mday, tm->tm_hour, tm->tm_min, tm->tm_sec,
             1900LL + tm->tm_year);
    return out;
}

char *ctime(const time_t *t)
{
    const struct tm *local = localtime(t);
    return local ? asctime(local) : NULL;
}

static int weeks_in(long long year)
{
    /* 53 when it ends on a Thursday or the one before on a Wednesday. */
    long long last = (year + year / 4 - year / 100 + year / 400) % 7, y = year - 1;
    return last == 4 || (y + y / 4 - y / 100 + y / 400) % 7 == 3 ? 53 : 52;
}

/* The week of ISO 8601 (C99 7.23.3.5) and the year it belongs to. */
static int iso_week(const struct tm *tm, long long *year)
{
    int week = (tm->tm_yday - (tm->tm_wday + 6) % 7 + 10) / 7;
    *year = tm->tm_year + 1900LL;
    if (week < 1) return weeks_in(--*year);
    if (week > weeks_in(*year)) { ++*year; return 1; }
    return week;
}

/* No room: 0, with the error POSIX.1-2024 gives it. */
static size_t no_room(void)
{
    errno = ERANGE;
    return 0;
}

/* C99 7.23.3.5's conversions as the C locale has them; %Z is nothing, as
 * a time does not say its zone's name. */
size_t __libc_strftime(char *buf, size_t size, const char *fmt, const struct tm *tm)
{
    size_t n = 0;
    char tmp[64];
    for (; *fmt; fmt++) {
        const char *piece = tmp, *more = NULL;
        size_t len;
        if (*fmt != '%' || !fmt[1]) {
            tmp[0] = *fmt;
            len = 1;
        } else {
            fmt++;
            /* No other digits, no eras. */
            if ((*fmt == 'E' || *fmt == 'O') && fmt[1]) fmt++;
            long long v = 0, year;
            int width = 2;
            char pad = '0';
            switch (*fmt) {
            case 'a': piece = day_names[(unsigned)tm->tm_wday % 7]; len = 3; goto copy;
            case 'A': piece = day_names[(unsigned)tm->tm_wday % 7]; len = strlen(piece); goto copy;
            case 'b':
            case 'h': piece = month_names[(unsigned)tm->tm_mon % 12]; len = 3; goto copy;
            case 'B': piece = month_names[(unsigned)tm->tm_mon % 12]; len = strlen(piece); goto copy;
            case 'c': more = "%a %b %e %H:%M:%S %Y"; break;
            case 'C': v = (tm->tm_year + 1900LL) / 100; break;
            case 'd': v = tm->tm_mday; break;
            case 'D':
            case 'x': more = "%m/%d/%y"; break;
            case 'e': v = tm->tm_mday; pad = ' '; break;
            case 'F': more = "%Y-%m-%d"; break;
            case 'g': iso_week(tm, &year); v = year % 100; break;
            case 'G': iso_week(tm, &v); width = 4; break;
            case 'H': v = tm->tm_hour; break;
            case 'I': v = tm->tm_hour % 12 ? tm->tm_hour % 12 : 12; break;
            case 'j': v = tm->tm_yday + 1LL; width = 3; break;
            case 'm': v = tm->tm_mon + 1LL; break;
            case 'M': v = tm->tm_min; break;
            case 'n': tmp[0] = '\n'; len = 1; goto copy;
            case 'p': piece = tm->tm_hour < 12 ? "AM" : "PM"; len = 2; goto copy;
            case 'r': more = "%I:%M:%S %p"; break;
            case 'R': more = "%H:%M"; break;
            case 'S': v = tm->tm_sec; break;
            case 't': tmp[0] = '\t'; len = 1; goto copy;
            case 'T':
            case 'X': more = "%H:%M:%S"; break;
            case 'u': v = tm->tm_wday ? tm->tm_wday : 7; width = 1; break;
            case 'U': v = (tm->tm_yday + 7LL - tm->tm_wday) / 7; break;
            case 'V': v = iso_week(tm, &year); break;
            case 'w': v = tm->tm_wday; width = 1; break;
            case 'W': v = (tm->tm_yday + 7LL - (tm->tm_wday + 6) % 7) / 7; break;
            case 'y': v = (tm->tm_year + 1900LL) % 100; break;
            case 'Y': v = tm->tm_year + 1900LL; width = 4; break;
            case 'z': {
                /* Hours and minutes east of UTC. */
                int minutes = (int)(local_offset() / 60), east = minutes >= 0;
                if (!east) minutes = -minutes;
                len = (size_t)snprintf(tmp, sizeof tmp, "%c%.2d%.2d", east ? '+' : '-', minutes / 60, minutes % 60);
                goto copy;
            }
            case 'Z': len = 0; goto copy;
            case '%': tmp[0] = '%'; len = 1; goto copy;
            default: tmp[0] = '%'; tmp[1] = *fmt; len = 2; goto copy;
            }
            if (more) {
                len = __libc_strftime(tmp, sizeof tmp, more, tm);
                goto copy;
            }
            char digits[24];
            unsigned long long left = v < 0 ? 0 - (unsigned long long)v : (unsigned long long)v;
            int k = 0;
            len = 0;
            do { digits[k++] = (char)('0' + left % 10); left /= 10; } while (left);
            if (v < 0) digits[k++] = '-';
            while (k < width) digits[k++] = pad;
            while (k) tmp[len++] = digits[--k];
        }
    copy:
        if (n + len >= size) return no_room();
        memcpy(buf + n, piece, len);
        n += len;
    }
    if (n >= size) return no_room();
    buf[n] = '\0';
    return n;
}

size_t strftime(char *buf, size_t size, const char *fmt, const struct tm *tm)
{
    if (__libc_locale && __libc_locale->strftime) return __libc_locale->strftime(buf, size, fmt, tm);
    return __libc_strftime(buf, size, fmt, tm);
}

int __libc_is_leap_year(long long y) { return is_leap(y); }
