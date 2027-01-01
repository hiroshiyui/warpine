/* SPDX-License-Identifier: GPL-3.0-or-later */
/* console_errors.c - every error the text console's calls answer that a
 * program can provoke, a line each (ADR-0251 decision 1), in
 * C:\CONSOLE_ERRORS.OUT. The lines and targets/call_errors.toml say the
 * same, which the integration test checks at both widths. It runs in a
 * window, and starts itself once without one. */
#include <stdio.h>
#include <string.h>
#include "console_errors.h"

#define OUTPUT   "C:\\CONSOLE_ERRORS.OUT"
/* The program without a window writes the one, then names it the other. */
#define DETACHED "C:\\CONSOLE_ERRORS.DET"
#define FINISHED "C:\\CONSOLE_ERRORS.FIN"

static int shown, failed;
static FILE *output;

void shows(const char *call, const char *error, ULONG want, ULONG got, const char *when)
{
    if (got == want) { shown++; fprintf(output, "ok   %s %s: %s\n", call, error, when); }
    else { failed++; fprintf(output, "FAIL %s %s: %s: answered %lu\n", call, error, when, (unsigned long)got); }
    fflush(output);
}

void needs(const char *what, ULONG got)
{
    if (got == NO_ERROR) return;
    failed++;
    fprintf(output, "FAIL needs %s: answered %lu\n", what, (unsigned long)got);
}

void start(PFNTHREAD thread)
{
    TID tid;
    needs("a thread", DosCreateThread(&tid, thread, 0, 0, 65536));
    DosSleep(300);
}

/* The program that has no window: every call on what it lacks says so. */
static int without_a_window(void)
{
    USHORT options = 0, row, column;
    KBDKEYINFO key;
    HKBD keyboard;
    HMOU mouse;

    output = fopen(DETACHED, "w");
    if (output == NULL) return 1;
    E(VioWrtTTY, ERROR_VIO_DETACHED, "a detached program", VioWrtTTY("x", 1, 0));
    E(VioGetCurPos, ERROR_VIO_DETACHED, "a detached program", VioGetCurPos(&row, &column, 0));
    E(VioPopUp, ERROR_VIO_DETACHED, "a detached program", VioPopUp(&options, 0));
    E(KbdCharIn, ERROR_KBD_DETACHED, "a detached program", KbdCharIn(&key, IO_NOWAIT, 0));
    E(KbdOpen, ERROR_KBD_DETACHED, "a detached program", KbdOpen(&keyboard));
    E(MouOpen, ERROR_MOU_DETACHED, "a detached program", MouOpen(NULL, &mouse));
    fclose(output);
    return DosMove((PSZ)DETACHED, (PSZ)FINISHED) != NO_ERROR;
}

static void start_without_a_window(void)
{
    CHAR args[CCHMAXPATH + 16], program[CCHMAXPATH], fail[40], line[200];
    RESULTCODES result = { 0, 0 };
    PTIB tib;
    PPIB pib;
    FILE *lines = NULL;
    int n, tries;

    DosGetInfoBlocks(&tib, &pib);
    DosQueryModuleName(pib->pib_hmte, sizeof program, program);
    n = sprintf(args, "%s", program) + 1;
    n += sprintf(args + n, "detached") + 1;
    args[n] = 0;
    DosDelete((PSZ)FINISHED);
    needs("a detached program", DosExecPgm(fail, sizeof fail, EXEC_BACKGROUND, (PSZ)args, NULL, &result, (PSZ)program));
    for (tries = 0; lines == NULL && tries < 150; tries++) {
        DosSleep(100);
        lines = fopen(FINISHED, "r");
    }
    needs("the detached program's lines", lines == NULL);
    if (lines == NULL) return;
    while (fgets(line, sizeof line, lines) != NULL) {
        if (strncmp(line, "ok ", 3) == 0) shown++; else failed++;
        fputs(line, output);
    }
    fclose(lines);
    DosDelete((PSZ)FINISHED);
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "detached") == 0) return without_a_window();
    output = fopen(OUTPUT, "w");
    if (output == NULL) return 1;
    VioWrtTTY("console_errors\r\n", 16, 0);
    start_without_a_window();
    screen();
    spaces();
    keyboard();
    mouse();
    keeper();
    fprintf(output, "console_errors: done, %d shown, %d failed\n", shown, failed);
    fclose(output);
    return failed ? 1 : 0;
}
