/* SPDX-License-Identifier: GPL-3.0-or-later */
/* libc_errors.h - what the parts of libc_errors share. */
#ifndef LIBC_ERRORS_H
#define LIBC_ERRORS_H

#define INCL_DOS
#define INCL_LONGLONG
#define INCL_DOSERRORS
#include <os2.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>

/* A line of the report, written past the C library's streams: those are
 * what is tested. */
void say(const char *fmt, ...) __attribute__((__format__(__printf__, 1, 2)));

/* One error provoked: "ok   FUNCTION ERRNO: when", or a FAIL line with what
 * came instead. The test holds the ok lines against
 * targets/libc_errors.toml. `failing` is true when the call returned what
 * says that it failed. */
void shows(const char *function, const char *error, int want, int failing, const char *when);
#define E(function, error, when, failing) NAMED(#function, #error, error, when, failing)
#define NAMED(function, error, want, when, failing) \
    do { errno = 0; int failing_ = (failing) != 0; shows(function, error, want, failing_, when); } while (0)

/* Something else that has to hold: a FAIL line when it does not. In the
 * mode `behaviour` what holds is said too. */
void holds(const char *what, int is_so);

/* A file of `bytes` bytes, lines of 16. */
#define TEXT_FILE "C:\\LIBCERR.TXT"
#define LINE      16
void text_file(int bytes);

/* A pipe's ends; the one that reads is closed in the first. */
HFILE pipe_without_reader(void);
HFILE pipe_to_read(void);

void streams(void);
void numbers(void);
void behaviour(void);
void ending(void);

#endif
