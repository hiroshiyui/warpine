/* SPDX-License-Identifier: GPL-3.0-or-later */
/* libc_internal.h - what the runtime's own files share. */
#ifndef WARPINE_LIBC_INTERNAL_H
#define WARPINE_LIBC_INTERNAL_H

#include <stddef.h>

/* Set up what the module's threads have each for themselves, errno and the
 * stack protector's value (crt0 and dll0, before anything can fail). */
void __libc_init_threads(void);

/* The thread's two words for the C++ runtime (ADR-0103). */
void *__libc_cxx_globals(void);

/* Destroy the C++ thread_local objects the calling thread has in this module
 * (stdlib.c; a WE module's). */
void __libc_end_thread(void);

/* Run the exit functions registered for a module (NULL: all). */
void __cxa_finalize(void *dso);

/* The environment block crt0 was given. */
extern char *__libc_env;

/* Flush and close every open stream (exit). */
void __libc_close_streams(void);

/* An OS/2 error code as an errno value. */
int __libc_errno_of(unsigned long rc);

/* A process-wide lock for the runtime's own state: the thread that has it,
 * or 0. One whose thread has ended goes to the next that wants it. */
typedef struct { volatile unsigned long owner; } libc_lock;
void __libc_lock(libc_lock *l);
void __libc_unlock(libc_lock *l);

/* A result as a double, with a range error when it is too large for one,
 * or so small that nothing is left (math.c). */
double __libc_narrow(long double r);

/* The calling thread's id. */
unsigned long __libc_thread_id(void);

/* A stream's lock (stdio.c), which a thread may take while it has it. */
struct _WARPINE_FILE;
void __libc_lock_stream(struct _WARPINE_FILE *f);
void __libc_unlock_stream(struct _WARPINE_FILE *f);

/* The exact decimal digits of a finite, non-negative double (dtoa.c):
 * the integer part's digits, then fraction digits until there are at
 * least `need_significant` significant ones and `need_fraction` fraction
 * ones, or the fraction ends. Returns the digit count; *nint is how many
 * belong to the integer part, *sticky whether a non-zero fraction is
 * left over. */
int __libc_dtoa(double v, char *out, int out_max, int need_significant, int need_fraction,
                int *nint, int *sticky);

/* What follows the locale (ADR-0235), set by setlocale: NULL as long as all
 * of it is the C locale's, and a function that is NULL is the C locale's.
 * The two about order say whether they could answer. */
struct tm;
struct libc_locale {
    char   point;       /* the decimal sign */
    size_t (*strftime)(char *buf, size_t size, const char *fmt, const struct tm *tm);
    int    (*strcoll)(const char *a, const char *b, int *order);
    int    (*strxfrm)(char *dst, const char *src, size_t n, size_t *len);
};
extern const struct libc_locale *__libc_locale;
static inline char __libc_point(void) { return __libc_locale ? __libc_locale->point : '.'; }

/* The C locale's strftime. */
size_t __libc_strftime(char *buf, size_t size, const char *fmt, const struct tm *tm);

/* The core of printf: write the formatted text through `put`. */
typedef void (*libc_sink)(void *ctx, const char *s, size_t n);
int __libc_format(libc_sink put, void *ctx, const char *fmt, __builtin_va_list ap);

#endif
