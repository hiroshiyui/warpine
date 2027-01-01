/* SPDX-License-Identifier: GPL-3.0-or-later */
/* console_errors.h - what the parts of console_errors share. */
#ifndef CONSOLE_ERRORS_H
#define CONSOLE_ERRORS_H

#define INCL_DOS
#define INCL_SUB
#define INCL_WINSTDVIO
#define INCL_GPI
#define INCL_DOSERRORS
#include <os2.h>

/* One error provoked: "ok   CALL ERROR: when", or a FAIL line with what
 * the call answered instead, in the file OUTPUT, the screen being what is
 * tested. The test holds the ok lines against targets/call_errors.toml. */
void shows(const char *call, const char *error, ULONG want, ULONG got, const char *when);
#define E(call, error, when, answer) shows(#call, #error, error, (answer), when)
/* A call of these arguments and the error, which most of its group have. */
#define BAD_VIO(call, ...) E(call, ERROR_VIO_INVALID_HANDLE, "no such handle", call(__VA_ARGS__, NO_SPACE))
#define BAD_PARMS(call, when, ...) E(call, ERROR_VIO_INVALID_PARMS, when, call(__VA_ARGS__))
#define BAD_KBD(call, ...) E(call, ERROR_KBD_INVALID_HANDLE, "no such handle", call(__VA_ARGS__, NO_KEYBOARD))
/* What has to work for the next errors to be provoked. */
void needs(const char *what, ULONG got);

/* Handles nothing has. */
#define NO_SPACE    77
#define NO_KEYBOARD 777
/* A place no screen and no space has. */
#define FAR 9000

/* Starts a thread, and gives it the time to come to its wait. */
void start(PFNTHREAD thread);

void screen(void);
void keeper(void);
void spaces(void);
void keyboard(void);
void mouse(void);

#endif
