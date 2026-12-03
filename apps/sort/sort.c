/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * sort.c - SORT.EXE (ADR-0152 addendum): the lines of the standard input
 * in order, on the standard output, as OS/2's Command Reference describes
 * it:
 *
 *   SORT [/R] [/+n] < input > output
 *
 *   /R   in reverse order
 *   /+n  compare from column n (1 is the first)
 *
 * Lines compare without regard to case (Warpine's choice, unverified),
 * and lines that compare equal keep their order. Ends with 0, or 2 for a
 * wrong command line or when memory runs out.
 */
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include "lines.h"

#define EXIT_OK    0
#define EXIT_ERROR 2

typedef struct {
    char *text;
    unsigned long index;   /* the line's place in the input: equal lines keep it */
    int had_cr;
} LINE;

static int opt_reverse;
static size_t opt_column;  /* 0-based */

/* The part of `s` from the sort column on ("" for a shorter line). */
static const char *key(const char *s)
{
    size_t len = strlen(s);
    return len > opt_column ? s + opt_column : "";
}

static int compare(const void *pa, const void *pb)
{
    const LINE *a = pa, *b = pb;
    int c = stricmp(key(a->text), key(b->text));

    if (c == 0) return a->index < b->index ? -1 : a->index > b->index;
    return opt_reverse ? -c : c;
}

static int usage(void)
{
    printf("usage: SORT [/R] [/+n] < input > output\r\n");
    return EXIT_ERROR;
}

int main(int argc, char **argv)
{
    LINE *lines = NULL;
    size_t count = 0, cap = 0, i;
    int a, had_cr;
    char *text;

    for (a = 1; a < argc; a++) {
        const char *arg = argv[a];
        if (arg[0] != '/') return usage();
        if (toupper((unsigned char)arg[1]) == 'R' && arg[2] == '\0') {
            opt_reverse = 1;
        } else if (arg[1] == '+' && isdigit((unsigned char)arg[2])) {
            char *end;
            unsigned long col = strtoul(arg + 2, &end, 10);
            if (*end != '\0' || col == 0) return usage();
            opt_column = col - 1;
        } else {
            return usage();
        }
    }
    LINE_READER in;
    line_reader_init(&in, stdin);
    while ((text = read_line(&in, &had_cr)) != NULL) {
        if (count == cap) {
            size_t want = cap ? cap * 2 : 256;
            LINE *more = realloc(lines, want * sizeof(LINE));
            if (!more) {
                printf("SORT: not enough memory\r\n");
                return EXIT_ERROR;
            }
            lines = more;
            cap = want;
        }
        lines[count].text = text;
        lines[count].index = count;
        lines[count].had_cr = had_cr;
        count++;
    }
    if (in.failed) {
        printf("SORT: not enough memory\r\n");
        return EXIT_ERROR;
    }
    qsort(lines, count, sizeof(LINE), compare);
    for (i = 0; i < count; i++) write_line(lines[i].text, lines[i].had_cr);
    return EXIT_OK;
}
