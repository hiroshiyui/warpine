/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_errors.h - what the parts of pm_errors share. */
#ifndef PM_ERRORS_H
#define PM_ERRORS_H

#define INCL_DOS
#define INCL_WIN
#define INCL_GPI
#define INCL_WINERRORS
#define INCL_GPIERRORS
#define INCL_SHLERRORS
#define INCL_WINHELP
#define INCL_DDF
#include <os2.h>

/* One error provoked: "ok   CALL ERROR: when" when `fails`, an expression
 * with the call, is true and WinGetLastError gives the error, else a FAIL
 * line. The test holds the ok lines against targets/call_errors.toml. */
#define P(call, error, when, fails) (forget(), gives(#call, #error, error, (fails) != 0, (when)))
void forget(void);
void gives(const char *call, const char *name, ULONG want, BOOL failed, const char *when);
/* The same of a call that answers its error. */
#define R(call, error, when, answer) answers(#call, #error, error, (answer), (when))
void answers(const char *call, const char *name, ULONG want, ULONG got, const char *when);
/* What has to work for the next errors to be provoked. */
void needs(const char *what, BOOL worked);

/* Numbers that are no window, and no other handle. */
#define BAD_HWND ((HWND)0x0DEAD)
#define BAD      0x0DEAD
/* A name longer than an atom's. */
extern CHAR long_name[300];
/* Memory without a page: nothing can be written there. */
extern PVOID nothing;
/* An address no memory is ever at: nothing can be read there either. */
#define NOWHERE ((PVOID)0xE0000000UL)

extern HAB hab;
extern HMQ hmq;
extern HWND frame, client;

void windows(void);
void messages(void);
void drawing(void);
void graphics(void);
void names(void);
void dialogs(void);
void shell(void);
void printing(void);
void drag(void);
void help(void);
/* The calls that need a queue, on a thread without one. */
void windows_without_queue(void);
void messages_without_queue(void);
void drawing_without_queue(void);
void printing_without_queue(void);

#endif
