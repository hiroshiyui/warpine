/* SPDX-License-Identifier: GPL-3.0-or-later */
/* libc/we_crt0.c - the start-up code of a WE program (Warpine's 64-bit
 * format, ADR-0179 / ADR-0180): `_start` gets, in RDI, RSI, RDX and RCX,
 * the module handle, 0, the environment and the command line (the
 * program's name, a NUL, its arguments, two NULs); it splits the
 * arguments at blanks into argv and ends the process with main's result.
 *
 * Only this start-up code for now: the C runtime ($(OS2_LIBC)) is 32-bit,
 * so a WE program uses the API alone (doc/TODOs.md, "WE"). */
#define INCL_DOS
#include <os2.h>

int main(int argc, char **argv);

/* At most this many arguments, and this many bytes of them. */
#define WE_MAX_ARGS 32
#define WE_ARG_BYTES 1024

static char we_args[WE_ARG_BYTES];
static char *we_argv[WE_MAX_ARGS + 1];

static int we_split(PCSZ cmd)
{
    int argc = 0;
    if (!cmd) {
        we_argv[0] = 0;
        return 0;
    }
    we_argv[argc++] = (char *)cmd;
    const char *src = cmd;
    while (*src) src++;                /* past the program's name */
    src++;
    char *dst = we_args;
    char *end = we_args + sizeof we_args - 1;
    while (*src && argc < WE_MAX_ARGS && dst < end) {
        while (*src == ' ' || *src == '\t') src++;
        if (!*src) break;
        we_argv[argc++] = dst;
        while (*src && *src != ' ' && *src != '\t' && dst < end) *dst++ = *src++;
        *dst++ = 0;
    }
    we_argv[argc] = 0;
    return argc;
}

void _start(HMODULE hmod, ULONG reserved, PCSZ env, PCSZ cmd)
{
    (void)hmod; (void)reserved; (void)env;
    int argc = we_split(cmd);
    DosExit(EXIT_PROCESS, (ULONG)main(argc, we_argv));
}
