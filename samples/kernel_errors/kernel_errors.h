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
 * that one's call answered (`other_program`), or OTHER_NOT_STARTED and why
 * it was not started. */
#define OTHER_NOT_STARTED 10000
ULONG other(char op, const char *name);
/* Programs of this one, each started by the one before, until one is not:
 * OTHER_NOT_STARTED and why. */
ULONG nested(void);
APIRET other_program(char op, const char *name);

/* Writes to `file` the first `bytes` of a module of `signature` and
 * `flags`, with nothing in it: MODULE_SIZE, or MODULE_SHORT, which ends
 * in its header. */
void module_file(const char *file, const char *signature, ULONG flags, ULONG bytes);
#define MODULE_SIZE  1024
#define NEW_HEADER   0x80
#define MODULE_SHORT (NEW_HEADER + 0x20)
#define LIBRARY      0x00008000UL
#define PROGRAM      0UL
#define LINK_ERRORS  0x00002000UL
/* A module's signature: this program's width, and the other. */
#ifdef __x86_64__
#define OURS   "WE"
#define OTHERS "LX"
#else
#define OURS   "LX"
#define OTHERS "WE"
#endif

void files(void);
void memory(void);
void modules(void);
void programs(void);
void threads_and_processes(void);
void sessions(void);
void semaphores(void);
void pipes(void);
void queues(void);
void languages(void);
void warpines_own(void);
void unicode(void);
/* What another one of this program does for it: `other` with k, p or w. */
APIRET other_thread_call(char op, const char *arg);
/* The same of the calls on sessions, S, T, U, R, Q and D. */
APIRET other_session_call(char op, const char *arg);
/* This program's path. */
PSZ this_program(void);

#endif
