/* SPDX-License-Identifier: GPL-3.0-or-later */
/* libc_errors.c - each errno that a function of the C library leaves, one
 * line each (targets/libc_errors.toml); with the argument `behaviour`, what
 * else the library promises where it can go wrong; with `ending`, while the
 * program ends. */
#include <string.h>
#include "libc_errors.h"

static int shown, failed, all;
static HFILE report;

void say(const char *fmt, ...)
{
    char line[300];
    va_list ap;
    ULONG done;
    va_start(ap, fmt);
    int n = vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    DosWrite(report, line, n < (int)sizeof line ? (ULONG)n : sizeof line - 1, &done);
}

void shows(const char *function, const char *error, int want, int failing, const char *when)
{
    int got = errno;
    if (got == want && failing) { shown++; say("ok   %s %s: %s\n", function, error, when); }
    else { failed++; say("FAIL %s %s: %s: %s, errno %d\n", function, error, when, failing ? "failed" : "did not fail", got); }
}

void holds(const char *what, int is_so)
{
    if (!is_so) { failed++; say("FAIL %s (errno %d)\n", what, errno); }
    else if (all) { shown++; say("ok   %s\n", what); }
}

void text_file(int bytes)
{
    FILE *f = fopen(TEXT_FILE, "w");
    holds("the file", f != NULL);
    for (int i = 0; i < bytes / LINE; i++) fprintf(f, "%015d\n", i);
    fclose(f);
}

HFILE pipe_without_reader(void)
{
    HFILE in, out;
    holds("a pipe", DosCreatePipe(&in, &out, 512) == NO_ERROR && DosClose(in) == NO_ERROR);
    return out;
}

HFILE pipe_to_read(void)
{
    HFILE in, out;
    holds("a pipe", DosCreatePipe(&in, &out, 512) == NO_ERROR);
    return in;
}

int main(int argc, char **argv)
{
    /* Started by numbers.c, where COMSPEC names a program that is not there. */
    if (argc > 1 && strcmp(argv[1], "no-shell") == 0) { errno = 0; return system("ver") == -1 ? 100 + errno : 1; }
    report = (HFILE)-1;
    if (DosDupHandle(1, &report) != NO_ERROR) return 2;
    int is_ending = argc > 1 && strcmp(argv[1], "ending") == 0;
    all = is_ending || (argc > 1 && strcmp(argv[1], "behaviour") == 0);
    if (is_ending) { ending(); return 0; }
    if (all) behaviour();
    else { streams(); numbers(); }
    DosDelete(TEXT_FILE);
    say("libc_errors: done, %d shown, %d failed\n", shown, failed);
    return failed ? 1 : 0;
}
