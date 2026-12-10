/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * host.c - HOST.EXE (ADR-0152 addendum): look a name or an address up.
 *
 *   HOST name      -> "name has address a.b.c.d" (and its aliases), and
 *                     "name has IPv6 address x:y::z" for each IPv6 one
 *   HOST a.b.c.d   -> "a.b.c.d is name"
 *   HOST x:y::z    -> "x:y::z is name"
 *
 * The IPv6 addresses come from getaddrinfo, Warpine's extension of
 * TCP/IP 4.0 (ADR-0181), in RFC 5952's form.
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

/* Print the name's IPv6 addresses (getaddrinfo); how many there were. */
static int ipv6_addresses(const char *name, const char *official)
{
    struct addrinfo hints, *res = NULL, *ai;
    char text[INET6_ADDRSTRLEN];
    int n = 0;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET6;
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(name, NULL, &hints, &res) != 0) return 0;
    for (ai = res; ai; ai = ai->ai_next) {
        const struct sockaddr_in6 *sin6 = (const struct sockaddr_in6 *)ai->ai_addr;
        if (inet_ntop(AF_INET6, &sin6->sin6_addr, text, sizeof(text))) {
            printf("%s has IPv6 address %s\n", official, text);
            n++;
        }
    }
    freeaddrinfo(res);
    return n;
}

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
    {
        struct sockaddr_in6 sin6;
        char name[NI_MAXHOST];
        memset(&sin6, 0, sizeof(sin6));
        if (inet_pton(AF_INET6, argv[1], &sin6.sin6_addr) == 1) {
            sin6.sin6_family = AF_INET6;
            if (getnameinfo((struct sockaddr *)&sin6, sizeof(sin6), name, sizeof(name), NULL, 0, NI_NAMEREQD) != 0) {
                printf("host: %s: %s\n", argv[1], why(HOST_NOT_FOUND));
                return 1;
            }
            printf("%s is %s\n", argv[1], name);
            return 0;
        }
    }
    a.s_addr = inet_addr(argv[1]);
    if (a.s_addr != INADDR_NONE) {
        he = gethostbyaddr((char *)&a, sizeof(a), AF_INET);
        if (!he) { printf("host: %s: %s\n", argv[1], why(h_errno)); return 1; }
        printf("%s is %s\n", argv[1], he->h_name);
        return 0;
    }
    he = gethostbyname(argv[1]);
    if (!he) {
        /* A name with IPv6 addresses only. */
        if (ipv6_addresses(argv[1], argv[1])) return 0;
        printf("host: %s: %s\n", argv[1], why(h_errno));
        return 1;
    }
    for (i = 0; he->h_addr_list[i]; i++) {
        memcpy(&a, he->h_addr_list[i], sizeof(a));
        printf("%s has address %s\n", he->h_name, inet_ntoa(a));
    }
    ipv6_addresses(argv[1], he->h_name);
    for (i = 0; he->h_aliases && he->h_aliases[i]; i++)
        printf("%s is an alias for %s\n", he->h_aliases[i], he->h_name);
    return 0;
}
