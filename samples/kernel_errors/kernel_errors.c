/* SPDX-License-Identifier: GPL-3.0-or-later */
/* kernel_errors.c - every error that the kernel's calls, Warpine's own, and
 * those on Unicode and locales answer and that a program can provoke, a
 * line each (ADR-0247 decision 1). The lines and targets/call_errors.toml
 * say the same, which the integration test checks at both widths. */
#include <stdio.h>
#include <string.h>
#include "kernel_errors.h"

static int shown, failed;
static CHAR program[CCHMAXPATH];

void shows(const char *call, const char *error, ULONG want, ULONG got, const char *when)
{
    if (got == want) { shown++; printf("ok   %s %s: %s\n", call, error, when); }
    else { failed++; printf("FAIL %s %s: %s: answered %lu\n", call, error, when, (unsigned long)got); }
}

void needs(const char *what, ULONG got)
{
    if (got == NO_ERROR) return;
    failed++;
    printf("FAIL needs %s: answered %lu\n", what, (unsigned long)got);
}

ULONG other(char op, const char *name)
{
    CHAR args[2 * CCHMAXPATH + 16], fail[40];
    RESULTCODES result = { 0, 0 };
    int n = sprintf(args, "%s", program) + 1;
    APIRET rc;
    n += sprintf(args + n, "child %c %s", op, name) + 1;
    args[n] = 0;
    rc = DosExecPgm(fail, sizeof fail, EXEC_SYNC, (PSZ)args, NULL, &result, (PSZ)program);
    return rc != NO_ERROR ? OTHER_NOT_STARTED + rc : result.codeResult;
}

PSZ this_program(void) { return program; }

ULONG nested(void) { return other('n', ""); }

int main(void)
{
    PTIB tib;
    PPIB pib;
    char *args;

    DosGetInfoBlocks(&tib, &pib);
    /* The arguments follow the program's name and its NUL. */
    args = pib->pib_pchcmd + strlen(pib->pib_pchcmd) + 1;
    DosQueryModuleName(pib->pib_hmte, sizeof program, program);
    if (strncmp(args, "child ", 6) == 0) {
        if (args[6] == 'n') return (int)nested();
        if (strchr("kpw", args[6]) != NULL) return (int)other_thread_call(args[6], args + 8);
        if (strchr("STURQD", args[6]) != NULL) return (int)other_session_call(args[6], args + 8);
        return (int)other_program(args[6], args + 8);
    }
    files();
    memory();
    modules();
    programs();
    threads_and_processes();
    sessions();
    semaphores();
    pipes();
    queues();
    languages();
    warpines_own();
    unicode();
    printf("kernel_errors: done, %d shown, %d failed\n", shown, failed);
    return failed ? 1 : 0;
}
