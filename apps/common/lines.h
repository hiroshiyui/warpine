/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * lines.h - reading text lines of any length, for the command-line tools
 * in apps/ (FIND.EXE, SORT.EXE, MORE.EXE; ADR-0152 addendum).
 *
 * read_line() returns the next line of a LINE_READER's file without its
 * line end ("\n" or "\r\n"), in a buffer the caller frees, or NULL at the
 * end of the input or when memory runs out: `failed` then tells which.
 * `*had_cr` tells whether the line ended in "\r\n", so a tool writes
 * lines back with the ending they came with. A Ctrl+Z ends the input for
 * good, as in OS/2 text files (code review 2026-12-03: the lines after
 * it were read too, and running out of memory looked like the end).
 */
#ifndef WARPINE_APPS_LINES_H
#define WARPINE_APPS_LINES_H

#include <stdio.h>
#include <stdlib.h>

/* The ASCII end-of-file mark that OS/2 text files may end with. */
#define LINES_CTRL_Z 0x1A

typedef struct {
    FILE *f;
    int ended;   /* the end, or a Ctrl+Z, was reached */
    int failed;  /* memory ran out: the lines read are not all of them */
} LINE_READER;

static void line_reader_init(LINE_READER *r, FILE *f)
{
    r->f = f;
    r->ended = 0;
    r->failed = 0;
}

static char *read_line(LINE_READER *r, int *had_cr)
{
    size_t len = 0, cap = 128;
    char *buf;
    int c = EOF;

    if (r->ended || r->failed) return NULL;
    buf = malloc(cap);
    if (!buf) { r->failed = 1; return NULL; }
    *had_cr = 0;
    while ((c = fgetc(r->f)) != EOF && c != '\n') {
        if (c == LINES_CTRL_Z) { c = EOF; break; }
        if (len + 1 >= cap) {
            char *more = realloc(buf, cap * 2);
            if (!more) { free(buf); r->failed = 1; return NULL; }
            buf = more;
            cap *= 2;
        }
        buf[len++] = (char)c;
    }
    if (c == EOF) r->ended = 1;
    if (c == EOF && len == 0) { free(buf); return NULL; }
    if (len > 0 && buf[len - 1] == '\r') { len--; *had_cr = 1; }
    buf[len] = '\0';
    return buf;
}

/* Writes `line` and the line end it came with. */
static void write_line(const char *line, int had_cr)
{
    fputs(line, stdout);
    fputs(had_cr ? "\r\n" : "\n", stdout);
}

#endif
