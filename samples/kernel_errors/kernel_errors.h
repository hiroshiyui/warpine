/* SPDX-License-Identifier: GPL-3.0-or-later */
/* kernel_errors.h - what the parts of kernel_errors share. */
#ifndef KERNEL_ERRORS_H
#define KERNEL_ERRORS_H

#define INCL_DOS
#define INCL_LONGLONG
#define INCL_DOSERRORS
#include <os2.h>

/* One error provoked: "ok   CALL ERROR: when", or a FAIL line with what
 * the call answered instead. The test holds the ok lines against
 * targets/call_errors.toml. */
void shows(const char *call, const char *error, ULONG want, ULONG got, const char *when);
#define E(call, error, when, answer) shows(#call, #error, error, (answer), (when))
/* What has to work for the next errors to be provoked. */
void needs(const char *what, ULONG got);

/* This program started as another one for `op` on the file `name`: what
 * that one's call answered (`other_program`). */
ULONG other(char op, const char *name);
APIRET other_program(char op, const char *name);

void files(void);
void memory(void);
void modules(void);

#endif
