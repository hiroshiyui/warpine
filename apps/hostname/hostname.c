/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * hostname.c - HOSTNAME.EXE (ADR-0152 addendum): the name of this host,
 * from gethostname(). Ends with 0, or 1 when the name cannot be read.
 */
#include <os2.h>
#include <stdio.h>
#include <types.h>
#include <netdb.h>

int main(void)
{
    char name[256];

    if (gethostname(name, sizeof(name)) != 0) {
        printf("hostname: the host name cannot be read\n");
        return 1;
    }
    name[sizeof(name) - 1] = '\0';
    printf("%s\n", name);
    return 0;
}
