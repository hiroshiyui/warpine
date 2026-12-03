/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * more.c - MORE.EXE (ADR-0152 addendum): the standard input one screen at
 * a time, as OS/2's Command Reference describes it:
 *
 *   MORE < file          command | MORE
 *
 * After each screenful it shows "-- More --" and waits for a key; any key
 * shows the next screenful. Lines longer than the screen is wide take as
 * many rows as they need. When the output is not the screen (redirected
 * to a file or a pipe) the text passes through without pauses (Warpine's
 * choice, unverified). Ends with 0, or 2 for a wrong command line.
 */
#define INCL_DOSFILEMGR
#define INCL_VIO
#define INCL_KBD
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "lines.h"

#define EXIT_OK    0
#define EXIT_ERROR 2

#define STDOUT_HANDLE   1
#define DEFAULT_ROWS    25
#define DEFAULT_COLUMNS 80
/* A character device's attribute bit for the standard output (console). */
#define DEVATTR_STDOUT  0x0002
#define MORE_PROMPT     "-- More --"

/* Whether the standard output is the screen. */
static int output_is_screen(void)
{
    ULONG type = 0, attr = 0;

    if (DosQueryHType(STDOUT_HANDLE, &type, &attr) != 0) return 0;
    return (type & 0xFF) == HANDTYPE_DEVICE && (attr & DEVATTR_STDOUT);
}

/* Shows the prompt, waits for a key and clears the prompt's row. */
static void pause_for_key(void)
{
    KBDKEYINFO key;

    fputs(MORE_PROMPT, stdout);
    fflush(stdout);
    KbdCharIn(&key, IO_WAIT, 0);
    fputs("\r          \r", stdout);
}

int main(int argc, char **argv)
{
    VIOMODEINFO mode;
    unsigned rows = DEFAULT_ROWS, columns = DEFAULT_COLUMNS, used = 0;
    int screen, had_cr;
    char *line;

    (void)argv;
    if (argc > 1) {
        printf("usage: MORE < file, or: command | MORE\r\n");
        return EXIT_ERROR;
    }
    screen = output_is_screen();
    mode.cb = sizeof(mode);
    if (screen && VioGetMode(&mode, 0) == 0 && mode.row > 1 && mode.col > 0) {
        rows = mode.row;
        columns = mode.col;
    }
    LINE_READER in;
    line_reader_init(&in, stdin);
    while ((line = read_line(&in, &had_cr)) != NULL) {
        if (screen) {
            size_t len = strlen(line);
            unsigned need = len == 0 ? 1 : (unsigned)((len + columns - 1) / columns);
            /* One row stays for the prompt. */
            if (used > 0 && used + need > rows - 1) {
                pause_for_key();
                used = 0;
            }
            used += need;
        }
        write_line(line, had_cr);
        free(line);
    }
    if (in.failed) {
        printf("MORE: not enough memory\r\n");
        return EXIT_ERROR;
    }
    return EXIT_OK;
}
