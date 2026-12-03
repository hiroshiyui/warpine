/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * host.c - HOST.EXE (ADR-0152 addendum): look a name or an address up.
 *
 *   HOST name      -> "name has address a.b.c.d" (and its aliases)
 *   HOST a.b.c.d   -> "a.b.c.d is name"
 *
 * Ends with 0 when it was found, 1 when not (the resolver's error is
 * named), 2 for a wrong command line.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>

static const char *why(int e)
{
    switch (e) {
    case HOST_NOT_FOUND: return "not found";
    case TRY_AGAIN:      return "no answer now, try again";
    case NO_RECOVERY:    return "the name server failed";
    case NO_ADDRESS:     return "no address for it";
    default:             return "not found";
    }
}

int main(int argc, char **argv)
{
    struct hostent *he;
    struct in_addr a;
    int i;

    if (argc != 2 || argv[1][0] == '-') {
        printf("usage: host name | host a.b.c.d\n");
        return 2;
    }
    a.s_addr = inet_addr(argv[1]);
    if (a.s_addr != INADDR_NONE) {
        he = gethostbyaddr((char *)&a, sizeof(a), AF_INET);
        if (!he) { printf("host: %s: %s\n", argv[1], why(h_errno)); return 1; }
        printf("%s is %s\n", argv[1], he->h_name);
        return 0;
    }
    he = gethostbyname(argv[1]);
    if (!he) { printf("host: %s: %s\n", argv[1], why(h_errno)); return 1; }
    for (i = 0; he->h_addr_list[i]; i++) {
        memcpy(&a, he->h_addr_list[i], sizeof(a));
        printf("%s has address %s\n", he->h_name, inet_ntoa(a));
    }
    for (i = 0; he->h_aliases && he->h_aliases[i]; i++)
        printf("%s is an alias for %s\n", he->h_aliases[i], he->h_name);
    return 0;
}
