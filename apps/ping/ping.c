/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * ping.c - PING.EXE, Warpine's ping (ADR-0152): ICMP echo requests to a
 * host through a raw ICMP socket, and the replies' round-trip times.
 *
 *   PING [-6] [-c count] [-s size] [-w seconds] host
 *
 * -6 pings over IPv6 (ADR-0181): ICMPv6 echo requests (RFC 4443) through a
 * raw ICMPv6 socket, the host's IPv6 address from getaddrinfo; its replies
 * come without an IP header, so their lines have no TTL.
 * -c the number of requests (default 4; 0 = until Ctrl+C), -s the bytes of
 * data in each (default 56), -w how long to wait for each reply (default
 * 2 s). Prints a line per reply and the statistics at the end, in the
 * 4.3BSD ping's form. Ends with 0 when a reply came, 1 when none did, 2 on
 * an error.
 */
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <netinet/ip.h>
#include <netinet/ip_icmp.h>
#include <netinet/icmp6.h>
#include <arpa/inet.h>
#include <netdb.h>

#define DEFAULT_COUNT   4
#define DEFAULT_SIZE    56
#define DEFAULT_WAIT    2
#define MAX_SIZE        8192
#define PACKET_MAX      (sizeof(struct ip) + ICMP_MINLEN + MAX_SIZE + 64)

static ULONG timer_hz;

/* Now, in microseconds of the high-resolution timer. */
static double now_us(void)
{
    QWORD t;
    DosTmrQueryTime(&t);
    return ((double)t.ulHi * 4294967296.0 + (double)t.ulLo) * 1e6 / (double)timer_hz;
}

/* The Internet checksum (RFC 1071). */
static u_short checksum(const void *data, int len)
{
    const u_char *p = data;
    u_long sum = 0;
    while (len > 1) { sum += (u_long)(p[0] << 8 | p[1]); p += 2; len -= 2; }
    if (len) sum += (u_long)(p[0] << 8);
    while (sum >> 16) sum = (sum & 0xFFFF) + (sum >> 16);
    return htons((u_short)~sum);
}

static void usage(void)
{
    printf("usage: ping [-6] [-c count] [-s size] [-w seconds] host\n");
}

/* Ping `host` over IPv6: `count` echo requests of `size` bytes, each
 * waited for `wait_s` seconds. The exit code as main's. */
static int ping6(const char *host, int count, int size, int wait_s, u_short ident)
{
    struct addrinfo hints, *res = NULL;
    struct sockaddr_in6 to;
    char text[INET6_ADDRSTRLEN];
    int s, i, sent = 0, received = 0;
    double tmin = 0, tmax = 0, tsum = 0;
    static u_char out[PACKET_MAX], in[PACKET_MAX];

    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET6;
    hints.ai_socktype = SOCK_RAW;
    hints.ai_protocol = IPPROTO_ICMPV6;
    if (getaddrinfo(host, NULL, &hints, &res) != 0 || !res) { printf("ping: unknown host %s\n", host); return 2; }
    memcpy(&to, res->ai_addr, sizeof(to));
    freeaddrinfo(res);
    s = socket(AF_INET6, SOCK_RAW, IPPROTO_ICMPV6);
    if (s < 0) { printf("ping: cannot open an ICMPv6 socket (error %d)\n", sock_errno()); return 2; }
    inet_ntop(AF_INET6, &to.sin6_addr, text, sizeof(text));
    printf("PING %s (%s): %d data bytes\n", host, text, size);
    for (i = 0; count == 0 || i < count; i++) {
        struct icmp6_hdr *req = (struct icmp6_hdr *)out;
        double start, deadline;
        int got = 0;

        memset(out, 0, sizeof(out));
        req->icmp6_type = ICMP6_ECHO_REQUEST;
        req->icmp6_id = htons(ident);
        req->icmp6_seq = htons((u_short)i);
        for (int k = 0; k < size; k++) out[sizeof(*req) + k] = (u_char)k;
        start = now_us();
        /* The kernel fills in ICMPv6's checksum (RFC 3542 §3.1). */
        if (sendto(s, (char *)out, (int)sizeof(*req) + size, 0, (struct sockaddr *)&to, sizeof(to)) < 0) {
            printf("ping: sendto failed (error %d)\n", sock_errno());
            soclose(s);
            return 2;
        }
        sent++;
        deadline = start + wait_s * 1e6;
        while (!got) {
            struct timeval tv;
            fd_set rd;
            struct sockaddr_in6 from;
            int fromlen = sizeof(from), n;
            double left = deadline - now_us();
            const struct icmp6_hdr *rep = (const struct icmp6_hdr *)in;

            if (left <= 0) break;
            tv.tv_sec = (long)(left / 1e6);
            tv.tv_usec = (long)(left - tv.tv_sec * 1e6);
            FD_ZERO(&rd);
            FD_SET(s, &rd);
            if (select(s + 1, &rd, NULL, NULL, &tv) <= 0) break;
            n = recvfrom(s, (char *)in, sizeof(in), 0, (struct sockaddr *)&from, &fromlen);
            if (n < (int)sizeof(*rep) || rep->icmp6_type != ICMP6_ECHO_REPLY
                || ntohs(rep->icmp6_id) != ident || ntohs(rep->icmp6_seq) != (u_short)i)
                continue;
            {
                double ms = (now_us() - start) / 1000.0;
                inet_ntop(AF_INET6, &from.sin6_addr, text, sizeof(text));
                printf("%d bytes from %s: icmp_seq=%d time=%.3f ms\n", n, text, i, ms);
                if (!received || ms < tmin) tmin = ms;
                if (ms > tmax) tmax = ms;
                tsum += ms;
                received++;
                got = 1;
            }
        }
        if (!got) printf("Request timed out: icmp_seq=%d\n", i);
        if (count == 0 || i + 1 < count) {
            double rest = 1000.0 - (now_us() - start) / 1000.0;
            if (rest > 0) DosSleep((ULONG)rest);
        }
    }
    soclose(s);
    printf("\n--- %s ping statistics ---\n", host);
    printf("%d packets transmitted, %d packets received, %d%% packet loss\n",
           sent, received, sent ? (sent - received) * 100 / sent : 0);
    if (received)
        printf("round-trip min/avg/max = %.3f/%.3f/%.3f ms\n", tmin, tsum / received, tmax);
    return received ? 0 : 1;
}

int main(int argc, char **argv)
{
    int count = DEFAULT_COUNT, size = DEFAULT_SIZE, wait_s = DEFAULT_WAIT, v6 = 0;
    const char *host = NULL;
    struct sockaddr_in to;
    struct hostent *he;
    int s, i, sent = 0, received = 0;
    double tmin = 0, tmax = 0, tsum = 0;
    u_short ident;
    PTIB tib;
    PPIB pib;
    static u_char out[PACKET_MAX], in[PACKET_MAX];

    for (i = 1; i < argc; i++) {
        if (strcmp(argv[i], "-6") == 0) {
            v6 = 1;
        } else if (argv[i][0] == '-' && argv[i][1] && !argv[i][2] && i + 1 < argc) {
            int v = atoi(argv[i + 1]);
            switch (argv[i][1]) {
            case 'c': count = v; break;
            case 's': size = v; break;
            case 'w': wait_s = v; break;
            default: usage(); return 2;
            }
            i++;
        } else if (argv[i][0] == '-' || host) {
            usage();
            return 2;
        } else {
            host = argv[i];
        }
    }
    if (!host || count < 0 || size < 0 || size > MAX_SIZE || wait_s < 1) { usage(); return 2; }
    DosTmrQueryFreq(&timer_hz);
    DosGetInfoBlocks(&tib, &pib);
    ident = (u_short)(pib->pib_ulpid & 0xFFFF);
    if (v6) return ping6(host, count, size, wait_s, ident);

    memset(&to, 0, sizeof(to));
    to.sin_family = AF_INET;
    to.sin_addr.s_addr = inet_addr((char *)host);
    if (to.sin_addr.s_addr == INADDR_NONE) {
        he = gethostbyname((char *)host);
        if (!he) { printf("ping: unknown host %s\n", host); return 2; }
        memcpy(&to.sin_addr, he->h_addr, sizeof(to.sin_addr));
    }
    s = socket(AF_INET, SOCK_RAW, IPPROTO_ICMP);
    if (s < 0) { printf("ping: cannot open an ICMP socket (error %d)\n", sock_errno()); return 2; }

    printf("PING %s (%s): %d data bytes\n", host, inet_ntoa(to.sin_addr), size);
    for (i = 0; count == 0 || i < count; i++) {
        struct icmp *req = (struct icmp *)out;
        double start, deadline;
        int got = 0;

        memset(out, 0, sizeof(out));
        req->icmp_type = ICMP_ECHO;
        req->icmp_id = htons(ident);
        req->icmp_seq = htons((u_short)i);
        for (int k = 0; k < size; k++) out[ICMP_MINLEN + k] = (u_char)k;
        req->icmp_cksum = checksum(out, ICMP_MINLEN + size);
        start = now_us();
        if (sendto(s, (char *)out, ICMP_MINLEN + size, 0, (struct sockaddr *)&to, sizeof(to)) < 0) {
            printf("ping: sendto failed (error %d)\n", sock_errno());
            soclose(s);
            return 2;
        }
        sent++;
        deadline = start + wait_s * 1e6;
        while (!got) {
            struct timeval tv;
            fd_set rd;
            struct sockaddr_in from;
            int fromlen = sizeof(from), n, hl;
            double left = deadline - now_us();
            struct ip *ip = (struct ip *)in;
            struct icmp *rep;

            if (left <= 0) break;
            tv.tv_sec = (long)(left / 1e6);
            tv.tv_usec = (long)(left - tv.tv_sec * 1e6);
            FD_ZERO(&rd);
            FD_SET(s, &rd);
            if (select(s + 1, &rd, NULL, NULL, &tv) <= 0) break;
            n = recvfrom(s, (char *)in, sizeof(in), 0, (struct sockaddr *)&from, &fromlen);
            if (n < (int)sizeof(struct ip)) continue;
            hl = ip->ip_hl * 4;
            if (n < hl + ICMP_MINLEN) continue;
            rep = (struct icmp *)(in + hl);
            if (rep->icmp_type != ICMP_ECHOREPLY || ntohs(rep->icmp_id) != ident || ntohs(rep->icmp_seq) != (u_short)i)
                continue;
            {
                double ms = (now_us() - start) / 1000.0;
                printf("%d bytes from %s: icmp_seq=%d ttl=%d time=%.3f ms\n",
                       n - hl, inet_ntoa(from.sin_addr), i, ip->ip_ttl, ms);
                if (!received || ms < tmin) tmin = ms;
                if (ms > tmax) tmax = ms;
                tsum += ms;
                received++;
                got = 1;
            }
        }
        if (!got) printf("Request timed out: icmp_seq=%d\n", i);
        if (count == 0 || i + 1 < count) {
            double rest = 1000.0 - (now_us() - start) / 1000.0;
            if (rest > 0) DosSleep((ULONG)rest);
        }
    }
    soclose(s);
    printf("\n--- %s ping statistics ---\n", host);
    printf("%d packets transmitted, %d packets received, %d%% packet loss\n",
           sent, received, sent ? (sent - received) * 100 / sent : 0);
    if (received)
        printf("round-trip min/avg/max = %.3f/%.3f/%.3f ms\n", tmin, tsum / received, tmax);
    return received ? 0 : 1;
}
