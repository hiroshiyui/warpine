/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * find.c - FIND.EXE (ADR-0152 addendum): the lines of files, or of the
 * standard input, that contain a string, as OS/2's Command Reference
 * describes it:
 *
 *   FIND [/V] [/C] [/N] [/I] "string" [[d:][path]file ...]
 *
 *   /V  the lines that do not contain the string
 *   /C  only the number of such lines
 *   /N  each line with its number, as [n]
 *   /I  upper and lower case alike
 *
 * Each file named is headed by "---------- NAME". Ends with 0 when a line
 * was found, 1 when none was, 2 for a wrong command line or a file that
 * cannot be read (Warpine's own codes).
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <ctype.h>
#include "lines.h"

#define EXIT_FOUND     0
#define EXIT_NOT_FOUND 1
#define EXIT_ERROR     2

static int opt_invert, opt_count, opt_number, opt_nocase;

/* Whether `needle` occurs in `hay`, with case or without. */
static int contains(const char *hay, const char *needle)
{
    size_t n = strlen(needle);

    if (!opt_nocase) return strstr(hay, needle) != NULL;
    for (; *hay; hay++)
        if (strnicmp(hay, needle, n) == 0) return 1;
    return n == 0;
}

/* Searches one input; returns how many lines matched. */
static unsigned long search(FILE *f, const char *name, const char *needle)
{
    unsigned long number = 0, matched = 0;
    int had_cr;
    char *line;

    if (name && !opt_count) printf("\r\n---------- %s\r\n", name);
    while ((line = read_line(f, &had_cr)) != NULL) {
        number++;
        if (contains(line, needle) != opt_invert) {
            matched++;
            if (!opt_count) {
                if (opt_number) printf("[%lu]", number);
                write_line(line, had_cr);
            }
        }
        free(line);
    }
    if (opt_count) {
        if (name) printf("---------- %s: %lu\r\n", name, matched);
        else printf("%lu\r\n", matched);
    }
    return matched;
}

static int usage(void)
{
    printf("usage: FIND [/V] [/C] [/N] [/I] \"string\" [file ...]\r\n");
    return EXIT_ERROR;
}

int main(int argc, char **argv)
{
    const char *needle = NULL;
    unsigned long matched = 0;
    int i, files = 0, failed = 0;

    for (i = 1; i < argc && argv[i][0] == '/'; i++) {
        if (strlen(argv[i]) != 2) return usage();
        switch (toupper((unsigned char)argv[i][1])) {
        case 'V': opt_invert = 1; break;
        case 'C': opt_count = 1; break;
        case 'N': opt_number = 1; break;
        case 'I': opt_nocase = 1; break;
        default: return usage();
        }
    }
    if (i >= argc) return usage();
    needle = argv[i++];
    for (; i < argc; i++) {
        FILE *f = fopen(argv[i], "rb");
        files++;
        if (!f) {
            printf("FIND: %s cannot be read\r\n", argv[i]);
            failed = 1;
            continue;
        }
        matched += search(f, argv[i], needle);
        fclose(f);
    }
    if (files == 0) matched = search(stdin, NULL, needle);
    if (failed) return EXIT_ERROR;
    return matched ? EXIT_FOUND : EXIT_NOT_FOUND;
}
