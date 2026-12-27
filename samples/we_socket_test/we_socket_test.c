/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * we_socket_test.c - a WE program's sockets (Warpine's 64-bit format)
 * through TCPIP64, the POSIX / RFC 3493 interface (ADR-0181): inet_pton /
 * inet_ntop, getaddrinfo with 64-bit records, getnameinfo, an IPv4 TCP
 * echo over loopback waited for with poll, select with a 64-bit timeval,
 * SO_RCVTIMEO, sock_errno's E* numbers, if_nametoindex; then (where the
 * host has ::1) the same over IPv6.
 *
 * Prints "PASS  <name>" / "FAIL  <name>", then
 * "we_socket_test: done <passed>/<total>".
 */

#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <errno.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <poll.h>
#include <unistd.h>
#include <net/if.h>
#include <netinet/ip_icmp.h>
#include <sys/ioctl.h>

/* An ICMP message is as it is on the wire in both program kinds (RFC 792:
 * three times of 32 bits; the longest member is an IPv4 header). */
_Static_assert(ICMP_TSLEN == 20 && sizeof(struct icmp) == 28, "struct icmp");

static int passed, total;

static void check(const char *name, int ok)
{
    total++;
    if (ok) passed++;
    printf("%s  %s\n", ok ? "PASS" : "FAIL", name);
}

/* A TCP exchange over the loopback of `family`, its listening address from
 * getaddrinfo; 0 when the host lacks it. */
static int echo(int family, const char *node, const char *label)
{
    struct addrinfo hints, *res = NULL;
    struct sockaddr_storage at;
    struct pollfd p;
    socklen_t len = sizeof(at);
    char host[NI_MAXHOST], buf[16], what[80];
    int srv, cli, conn, rc;

    memset(&hints, 0, sizeof(hints));
    hints.ai_family = family;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICHOST;
    if (getaddrinfo(node, "0", &hints, &res) != 0) return 0;
    srv = socket(res->ai_family, res->ai_socktype, 0);
    if (srv < 0 || bind(srv, res->ai_addr, res->ai_addrlen) != 0) {
        freeaddrinfo(res);
        if (srv >= 0) close(srv);
        return 0;
    }
    snprintf(what, sizeof(what), "%s: getaddrinfo's 64-bit record (ai_addrlen %u)", label, (unsigned)res->ai_addrlen);
    check(what, res->ai_next == NULL && res->ai_addrlen == (family == AF_INET ? 16u : 28u));
    freeaddrinfo(res);
    rc = getsockname(srv, (struct sockaddr *)&at, &len) == 0 && listen(srv, 1) == 0;
    snprintf(what, sizeof(what), "%s: bind, getsockname, listen", label);
    check(what, rc);
    cli = socket(family, SOCK_STREAM, 0);
    snprintf(what, sizeof(what), "%s: connect", label);
    check(what, connect(cli, (struct sockaddr *)&at, len) == 0);
    conn = accept(srv, NULL, NULL);
    send(cli, "ping", 4, 0);
    p.fd = conn;
    p.events = POLLIN;
    p.revents = 0;
    snprintf(what, sizeof(what), "%s: poll sees the data", label);
    check(what, poll(&p, 1, 2000) == 1 && (p.revents & POLLIN));
    memset(buf, 0, sizeof(buf));
    snprintf(what, sizeof(what), "%s: accept, send, recv (ssize_t)", label);
    check(what, conn >= 0 && recv(conn, buf, sizeof(buf), 0) == 4 && memcmp(buf, "ping", 4) == 0);
    rc = getnameinfo((struct sockaddr *)&at, len, host, sizeof(host), NULL, 0, NI_NUMERICHOST);
    snprintf(what, sizeof(what), "%s: getnameinfo gives %s", label, rc == 0 ? host : "?");
    check(what, rc == 0 && strcmp(host, node) == 0);
    close(conn);
    close(cli);
    close(srv);
    return 1;
}

int main(void)
{
    struct in6_addr a6;
    struct timeval tv;
    fd_set rd;
    char text[INET6_ADDRSTRLEN], name[IF_NAMESIZE], buf[4];
    socklen_t len;
    int u, rc;

    check("the records are LP64's", sizeof(void *) == 8 && sizeof(struct addrinfo) == 48
          && sizeof(struct in_addr) == 4 && sizeof(struct timeval) == 16);
    check("inet_pton / inet_ntop", inet_pton(AF_INET6, "2001:DB8::1", &a6) == 1
          && inet_ntop(AF_INET6, &a6, text, sizeof(text)) == text && strcmp(text, "2001:db8::1") == 0);
    check("inet_ntop's short buffer: NULL", inet_ntop(AF_INET6, &a6, text, 4) == NULL);
    check("gai_strerror", strlen(gai_strerror(EAI_NONAME)) > 0);

    check("IPv4 over loopback", echo(AF_INET, "127.0.0.1", "IPv4"));
    if (!echo(AF_INET6, "::1", "IPv6")) printf("skipped: no IPv6 loopback\n");

    /* A receive timeout of a 64-bit timeval, then select with one. */
    u = socket(AF_INET, SOCK_DGRAM, 0);
    tv.tv_sec = 1;
    tv.tv_usec = 0;
    rc = setsockopt(u, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    memset(&tv, 0, sizeof(tv));
    len = sizeof(tv);
    check("SO_RCVTIMEO as a 16-byte timeval", rc == 0
          && getsockopt(u, SOL_SOCKET, SO_RCVTIMEO, &tv, &len) == 0 && len == 16 && tv.tv_sec == 1);
    check("recv times out: -1 and EWOULDBLOCK", recv(u, buf, sizeof(buf), 0) == -1 && sock_errno() == EWOULDBLOCK);
    FD_ZERO(&rd);
    FD_SET(u, &rd);
    tv.tv_sec = 0;
    tv.tv_usec = 100000;
    check("select with a 64-bit timeval: nothing ready", select(0, &rd, NULL, NULL, &tv) == 0);
    close(u);
    check("close of no socket: -1 and EBADF", close(0x7777) == -1 && sock_errno() == EBADF);

    check("if_nametoindex / if_indextoname", if_indextoname(if_nametoindex("lo"), name) != NULL
          && strcmp(name, "lo") == 0);
    check("gethostname", gethostname(text, sizeof(text)) == 0 && text[0] != 0);

    /* The interface list with 64-bit records (ADR-0181 addendum): the
     * loopback in SIOCGIFCONF, its flags a long, its MTU. */
    {
        struct ifreq reqs[32], one;
        struct ifconf conf;
        int s = socket(AF_INET, SOCK_DGRAM, 0), i, n, found = 0;
        check("the 64-bit records' sizes", sizeof(struct ifreq) == 32 && sizeof(struct ifconf) == 16);
        conf.ifc_len = sizeof(reqs);
        conf.ifc_buf = (char *)reqs;
        n = ioctl(s, SIOCGIFCONF, &conf) == 0 ? (int)(conf.ifc_len / (long)sizeof(struct ifreq)) : -1;
        for (i = 0; i < n; i++) {
            const struct sockaddr_in *a = (const struct sockaddr_in *)&reqs[i].ifr_addr;
            if (a->sin_family == AF_INET && a->sin_addr.s_addr == htonl(INADDR_LOOPBACK)) { one = reqs[i]; found = 1; }
        }
        check("SIOCGIFCONF lists the loopback", found);
        one.ifr_flags = -1L;
        check("SIOCGIFFLAGS: IFF_LOOPBACK, the long's upper half cleared",
              found && ioctl(s, SIOCGIFFLAGS, &one) == 0 && (one.ifr_flags & IFF_LOOPBACK) && (one.ifr_flags >> 32) == 0);
        check("SIOCGIFMTU", found && ioctl(s, SIOCGIFMTU, &one) == 0 && one.ifr_mtu >= 576);
        close(s);
    }

    /* Buffers past 4 GB (ADR-0210 stage 6): memory asked for with
     * WRP_OBJ_AREA lies in the reservation area (ADR-0213 addendum), and
     * send / recv and sendto / recvfrom take buffers there. */
    {
        PVOID far = 0;
        struct sockaddr_in at;
        int a = socket(AF_INET, SOCK_DGRAM, 0), b = socket(AF_INET, SOCK_DGRAM, 0);
        char *f;
        if (DosAllocMem(&far, 0x1000000, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR
            || (ULONG_PTR)far < 0x8000000000UL) {
            printf("skipped: no memory past 4 GB\n");
        } else {
            f = far;
            memset(&at, 0, sizeof(at));
            at.sin_family = AF_INET;
            at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
            len = sizeof(at);
            rc = bind(a, (struct sockaddr *)&at, sizeof(at)) == 0 && getsockname(a, (struct sockaddr *)&at, &len) == 0
                 && connect(b, (struct sockaddr *)&at, sizeof(at)) == 0;
            tv.tv_sec = 2;
            tv.tv_usec = 0;
            setsockopt(a, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
            memcpy(f, "from past 4 GB", 14);
            check("send and recv with buffers past 4 GB", rc && send(b, f, 14, 0) == 14
                  && recv(a, f + 0x1000, 0x1000, 0) == 14 && memcmp(f + 0x1000, "from past 4 GB", 14) == 0
                  && f[0x1000 + 14] == 0);
            /* Across a page boundary, the last bytes kept as they were. */
            f[0x3000 + 5] = '!';
            len = sizeof(at);
            check("sendto and recvfrom with buffers past 4 GB",
                  rc && sendto(b, f + 0x1FFC, 0, 0, NULL, 0) == 0 && recv(a, f + 0x1800, 16, 0) == 0
                  && sendto(b, f, 14, 0, (struct sockaddr *)&at, sizeof(at)) == 14
                  && recvfrom(a, f + 0x2FFC, 9, 0, (struct sockaddr *)&at, &len) == 9
                  && memcmp(f + 0x2FFC, "from past", 9) == 0 && f[0x3005] == '!');
            /* More than a megabyte asked: what the socket has comes. */
            check("a receive of 2 MB past 4 GB takes what there is", rc && send(b, "x", 1, 0) == 1
                  && recv(a, f, 0x200000, 0) == 1 && f[0] == 'x' && f[1] == 'r');
            /* The other calls' pointers there: addresses with their
             * lengths' places, options, names, poll's records. */
            {
                struct sockaddr_in *fa = (struct sockaddr_in *)(f + 0x4FFC); /* across two pages */
                socklen_t *fl = (socklen_t *)(f + 0x6000);
                struct timeval *ft = (struct timeval *)(f + 0x6100);
                struct pollfd *fp = (struct pollfd *)(f + 0x6200);
                char *text = f + 0x7000, *host = f + 0x7100;
                int c = socket(AF_INET, SOCK_DGRAM, 0), d = socket(AF_INET, SOCK_DGRAM, 0);
                memset(fa, 0, sizeof(*fa));
                fa->sin_family = AF_INET;
                fa->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
                *fl = sizeof(*fa);
                check("bind, getsockname and connect with addresses past 4 GB",
                      bind(c, (struct sockaddr *)fa, sizeof(*fa)) == 0
                      && getsockname(c, (struct sockaddr *)fa, fl) == 0 && *fl == sizeof(*fa) && fa->sin_port != 0
                      && connect(d, (struct sockaddr *)fa, sizeof(*fa)) == 0);
                ft->tv_sec = 3;
                ft->tv_usec = 0;
                *fl = sizeof(*ft);
                check("setsockopt and getsockopt with values past 4 GB",
                      setsockopt(c, SOL_SOCKET, SO_RCVTIMEO, ft, sizeof(*ft)) == 0
                      && (ft->tv_sec = 0, getsockopt(c, SOL_SOCKET, SO_RCVTIMEO, ft, fl)) == 0 && *fl == 16 && ft->tv_sec == 3);
                fp->fd = c;
                fp->events = POLLIN;
                fp->revents = 0;
                check("poll with its records past 4 GB", sendto(d, "addr", 4, 0, (struct sockaddr *)fa, sizeof(*fa)) == 4
                      && poll(fp, 1, 2000) == 1 && (fp->revents & POLLIN));
                memset(fa, 0, sizeof(*fa));
                *fl = sizeof(*fa);
                check("recvfrom gives the sender's address past 4 GB",
                      recvfrom(c, f + 0x8000, 16, 0, (struct sockaddr *)fa, fl) == 4 && memcmp(f + 0x8000, "addr", 4) == 0
                      && *fl == sizeof(*fa) && fa->sin_family == AF_INET && fa->sin_addr.s_addr == htonl(INADDR_LOOPBACK));
                memcpy(text, "127.0.0.1", 10);
                check("inet_pton and inet_ntop past 4 GB, the result the program's pointer",
                      inet_pton(AF_INET, text, f + 0x7200) == 1 && *(unsigned *)(f + 0x7200) == htonl(INADDR_LOOPBACK)
                      && inet_ntop(AF_INET, f + 0x7200, host, 32) == host && strcmp(host, "127.0.0.1") == 0);
                memset(host, 0, 64);
                check("getnameinfo and gethostname past 4 GB",
                      getnameinfo((struct sockaddr *)fa, sizeof(*fa), host, 64, NULL, 0, NI_NUMERICHOST) == 0
                      && strcmp(host, "127.0.0.1") == 0 && gethostname(text, 64) == 0 && text[0] != 0);
                memcpy(text, "lo", 3);
                check("interface names past 4 GB", if_nametoindex(text) != 0
                      && if_indextoname(if_nametoindex(text), host) == host && strcmp(host, "lo") == 0);
                /* Round twenty-one (ADR-0213 stage 4): the calls that
                 * refused memory there. select's sets and its timeout;
                 * ioctl's int, and an interface list whose record and
                 * buffer both lie there; getaddrinfo's names, hints and
                 * its result's place. */
                {
                    fd_set *fr = (fd_set *)(f + 0x9000);
                    struct timeval *wait = (struct timeval *)(f + 0xA000);
                    int *count = (int *)(f + 0xA100);
                    struct ifconf *conf = (struct ifconf *)(f + 0xA200);
                    struct ifreq *list = (struct ifreq *)(f + 0xBFF0); /* across two pages */
                    struct addrinfo *hint = (struct addrinfo *)(f + 0xD000), **res = (struct addrinfo **)(f + 0xD100);
                    char *node = f + 0xD200, *service = f + 0xD300;
                    int i, n, lo = 0;
                    FD_ZERO(fr);
                    FD_SET(c, fr);
                    wait->tv_sec = 2;
                    wait->tv_usec = 0;
                    *count = -1;
                    check("select with its set and timeout past 4 GB",
                          send(d, "sel", 3, 0) == 3
                          && select(c + 1, fr, NULL, NULL, wait) == 1 && FD_ISSET(c, fr));
                    check("ioctl(FIONREAD) writes its int past 4 GB", ioctl(c, FIONREAD, count) == 0 && *count == 3
                          && recv(c, f + 0x8000, 16, 0) == 3);
                    conf->ifc_len = 8 * (long)sizeof(struct ifreq);
                    conf->ifc_req = list;
                    n = ioctl(c, SIOCGIFCONF, conf) == 0 ? (int)(conf->ifc_len / (long)sizeof(struct ifreq)) : -1;
                    for (i = 0; i < n; i++) lo |= strcmp(list[i].ifr_name, "lo") == 0;
                    check("SIOCGIFCONF with its record and list past 4 GB", lo && conf->ifc_req == list);
                    memcpy(list[0].ifr_name, "lo", 3);
                    check("SIOCGIFFLAGS with its record past 4 GB",
                          ioctl(c, SIOCGIFFLAGS, &list[0]) == 0 && (list[0].ifr_flags & IFF_LOOPBACK));
                    memset(hint, 0, sizeof(*hint));
                    hint->ai_family = AF_INET;
                    hint->ai_socktype = SOCK_STREAM;
                    hint->ai_flags = AI_NUMERICHOST | AI_NUMERICSERV;
                    memcpy(node, "127.0.0.1", 10);
                    memcpy(service, "7", 2);
                    *res = (struct addrinfo *)-1;
                    check("getaddrinfo with its names, hints and result's place past 4 GB",
                          getaddrinfo(node, service, hint, res) == 0 && *res && (*res)->ai_family == AF_INET
                          && (*res)->ai_addrlen == sizeof(struct sockaddr_in)
                          && ((struct sockaddr_in *)(*res)->ai_addr)->sin_port == htons(7));
                    if (*res && *res != (struct addrinfo *)-1) freeaddrinfo(*res);
                    /* A place that is no memory fails as below 4 GB. */
                    check("a result's place that is no memory fails the call",
                          getaddrinfo(node, service, hint, (struct addrinfo **)0x700000000000UL) != 0
                          && send(d, (void *)0x700000000000UL, 4, 0) == -1 && sock_errno() == EFAULT);
                }
                close(c);
                close(d);
            }
        }
        close(a);
        close(b);
    }

    printf("we_socket_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
