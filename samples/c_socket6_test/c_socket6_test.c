/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * c_socket6_test.c - IPv6 for 32-bit programs, Warpine's extension of
 * TCP/IP 4.0 (ADR-0181), through the SDK's headers: inet_pton / inet_ntop
 * (RFC 5952's text), in6addr_loopback, getaddrinfo / freeaddrinfo /
 * getnameinfo / gai_strerror, then (where the host has an IPv6 loopback)
 * AF_INET6 TCP over ::1 with sockaddr_in6 and IPV6_V6ONLY, and an IPv4
 * datagram reaching an IPv6 socket as a v4-mapped address.
 *
 * Prints "PASS  <name>" / "FAIL  <name>", then
 * "c_socket6_test: done <passed>/<total>".
 */

#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <nerrno.h>

static int passed, total;

static void check(const char *name, int ok)
{
    total++;
    if (ok) passed++;
    printf("%s  %s\n", ok ? "PASS" : "FAIL", name);
}

static void text_checks(void)
{
    struct in6_addr a6;
    struct in_addr a4;
    char buf[INET6_ADDRSTRLEN];
    check("inet_pton(AF_INET6)", inet_pton(AF_INET6, "2001:DB8:0:0::0:1", &a6) == 1
          && a6.s6_addr[0] == 0x20 && a6.s6_addr[1] == 0x01 && a6.s6_addr[15] == 1);
    check("inet_ntop(AF_INET6): RFC 5952's form",
          inet_ntop(AF_INET6, &a6, buf, sizeof(buf)) == buf && strcmp(buf, "2001:db8::1") == 0);
    check("inet_pton(AF_INET)", inet_pton(AF_INET, "192.0.2.1", &a4) == 1 && a4.s_addr == htonl(0xC0000201UL));
    check("inet_ntop(AF_INET)", inet_ntop(AF_INET, &a4, buf, sizeof(buf)) != NULL && strcmp(buf, "192.0.2.1") == 0);
    check("inet_pton: not an address", inet_pton(AF_INET6, "2001:db8::g", &a6) == 0);
    check("inet_ntop: a short buffer", inet_ntop(AF_INET, &a4, buf, 4) == NULL);
    check("in6addr_loopback is ::1", IN6_IS_ADDR_LOOPBACK(&in6addr_loopback)
          && IN6_IS_ADDR_UNSPECIFIED(&in6addr_any));
}

static void addrinfo_checks(void)
{
    struct addrinfo hints, *res = NULL;
    const struct sockaddr_in *sin;
    const struct sockaddr_in6 *sin6;
    char host[NI_MAXHOST], serv[NI_MAXSERV];
    int rc;

    memset(&hints, 0, sizeof(hints));
    hints.ai_flags = AI_NUMERICHOST;
    hints.ai_socktype = SOCK_STREAM;
    rc = getaddrinfo("127.0.0.1", "80", &hints, &res);
    sin = res ? (const struct sockaddr_in *)res->ai_addr : NULL;
    check("getaddrinfo(127.0.0.1, 80)", rc == 0 && res != NULL && res->ai_family == AF_INET
          && res->ai_addrlen == sizeof(struct sockaddr_in) && sin->sin_port == htons(80)
          && sin->sin_addr.s_addr == htonl(INADDR_LOOPBACK) && res->ai_next == NULL);
    if (rc == 0) {
        rc = getnameinfo(res->ai_addr, res->ai_addrlen, host, sizeof(host), serv, sizeof(serv),
                         NI_NUMERICHOST | NI_NUMERICSERV);
        check("getnameinfo, numerically", rc == 0 && strcmp(host, "127.0.0.1") == 0 && strcmp(serv, "80") == 0);
        freeaddrinfo(res);
    }

    memset(&hints, 0, sizeof(hints));
    hints.ai_flags = AI_PASSIVE;
    hints.ai_family = AF_INET6;
    hints.ai_socktype = SOCK_DGRAM;
    res = NULL;
    rc = getaddrinfo(NULL, "5000", &hints, &res);
    sin6 = res ? (const struct sockaddr_in6 *)res->ai_addr : NULL;
    check("getaddrinfo(NULL, AI_PASSIVE, AF_INET6) is ::", rc == 0 && res != NULL && res->ai_family == AF_INET6
          && res->ai_addrlen == sizeof(struct sockaddr_in6) && sin6->sin6_family == AF_INET6
          && IN6_IS_ADDR_UNSPECIFIED(&sin6->sin6_addr) && sin6->sin6_port == htons(5000));
    if (rc == 0) freeaddrinfo(res);

    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    res = NULL;
    rc = getaddrinfo("localhost", NULL, &hints, &res);
    check("getaddrinfo(localhost) from the host's resolver", rc == 0 && res != NULL && res->ai_family == AF_INET);
    if (rc == 0) freeaddrinfo(res);

    hints.ai_flags = 0x40000000;
    check("bad flags: EAI_BADFLAGS", getaddrinfo("localhost", NULL, &hints, &res) == EAI_BADFLAGS);
    hints.ai_flags = 0;
    hints.ai_family = 99;
    check("a bad family: EAI_FAMILY", getaddrinfo("localhost", NULL, &hints, &res) == EAI_FAMILY);
    check("gai_strerror", gai_strerror(EAI_NONAME) != NULL && gai_strerror(EAI_NONAME)[0] != 0);
}

/* A socket bound to ::1 and listening; -1 when the host has no IPv6 loopback. */
static int listen6(struct sockaddr_in6 *at)
{
    int s = socket(AF_INET6, SOCK_STREAM, 0);
    int len = sizeof(*at);
    if (s < 0) return -1;
    memset(at, 0, sizeof(*at));
    at->sin6_family = AF_INET6;
    at->sin6_addr = in6addr_loopback;
    if (bind(s, (struct sockaddr *)at, sizeof(*at)) != 0
        || getsockname(s, (struct sockaddr *)at, &len) != 0 || listen(s, 1) != 0) {
        soclose(s);
        return -1;
    }
    return s;
}

static void ipv6_checks(void)
{
    struct sockaddr_in6 at, peer, any6, from;
    struct sockaddr_in to4;
    char host[NI_MAXHOST], buf[16];
    int srv, cli, conn, u6, u4, len, on = 1, off = 0, rc;

    srv = listen6(&at);
    if (srv < 0) {
        printf("skipped: no IPv6 loopback (error %d)\n", sock_errno());
        return;
    }
    check("bind / listen on ::1", at.sin6_family == AF_INET6 && at.sin6_port != 0);
    cli = socket(AF_INET6, SOCK_STREAM, 0);
    check("IPV6_V6ONLY", setsockopt(cli, IPPROTO_IPV6, IPV6_V6ONLY, (char *)&on, sizeof(on)) == 0);
    check("connect to [::1]", connect(cli, (struct sockaddr *)&at, sizeof(at)) == 0);
    len = sizeof(peer);
    conn = accept(srv, (struct sockaddr *)&peer, &len);
    check("accept gives a sockaddr_in6", conn >= 0 && len == sizeof(peer) && peer.sin6_family == AF_INET6
          && IN6_IS_ADDR_LOOPBACK(&peer.sin6_addr));
    check("getnameinfo of the peer", getnameinfo((struct sockaddr *)&peer, len, host, sizeof(host), NULL, 0,
                                                 NI_NUMERICHOST) == 0 && strcmp(host, "::1") == 0);
    memset(buf, 0, sizeof(buf));
    check("data over IPv6", send(cli, "six", 3, 0) == 3 && recv(conn, buf, sizeof(buf), 0) == 3
          && memcmp(buf, "six", 3) == 0);
    soclose(conn);
    soclose(cli);
    soclose(srv);

    /* An IPv4 datagram reaches a dual-stack socket as ::ffff:127.0.0.1. */
    u6 = socket(AF_INET6, SOCK_DGRAM, 0);
    setsockopt(u6, IPPROTO_IPV6, IPV6_V6ONLY, (char *)&off, sizeof(off));
    memset(&any6, 0, sizeof(any6));
    any6.sin6_family = AF_INET6;
    len = sizeof(any6);
    if (bind(u6, (struct sockaddr *)&any6, sizeof(any6)) != 0
        || getsockname(u6, (struct sockaddr *)&any6, &len) != 0) {
        printf("skipped: no dual-stack socket (error %d)\n", sock_errno());
        soclose(u6);
        return;
    }
    u4 = socket(AF_INET, SOCK_DGRAM, 0);
    memset(&to4, 0, sizeof(to4));
    to4.sin_family = AF_INET;
    to4.sin_port = any6.sin6_port;
    to4.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    sendto(u4, "four", 4, 0, (struct sockaddr *)&to4, sizeof(to4));
    len = sizeof(from);
    rc = recvfrom(u6, buf, sizeof(buf), 0, (struct sockaddr *)&from, &len);
    check("an IPv4 sender is a v4-mapped address", rc == 4 && from.sin6_family == AF_INET6
          && IN6_IS_ADDR_V4MAPPED(&from.sin6_addr) && from.sin6_addr.s6_addr[15] == 1);
    soclose(u4);
    soclose(u6);
}

int main(void)
{
    text_checks();
    addrinfo_checks();
    ipv6_checks();
    printf("c_socket6_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
