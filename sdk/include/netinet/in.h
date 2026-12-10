/* SPDX-License-Identifier: GPL-3.0-or-later */
/* netinet/in.h - Internet addresses and byte order (OS/2 TCP/IP 4.0,
 * TCP32DLL), for GCC and clang. */
#ifndef WARPINE_NETINET_IN_H
#define WARPINE_NETINET_IN_H

#include <types.h>

#ifdef __cplusplus
extern "C" {
#endif

#define IPPROTO_IP    0
#define IPPROTO_ICMP  1
#define IPPROTO_TCP   6
#define IPPROTO_UDP   17
#define IPPROTO_IPV6  41

/* IPPROTO_IP's options, as Open Watcom's OS/2 netinet/in.h numbers them:
 * an int, a u_char (the multicast TTL and loop), an in_addr (the multicast
 * interface) or a struct ip_mreq (ADR-0181). */
#define IP_MULTICAST_IF    2
#define IP_MULTICAST_TTL   3
#define IP_MULTICAST_LOOP  4
#define IP_ADD_MEMBERSHIP  5
#define IP_DROP_MEMBERSHIP 6
#define IP_TOS             8
#define IP_TTL             9

/* IPPROTO_IPV6's options (RFC 3493, RFC 3542): Warpine's own numbers,
 * BSD's (ADR-0181). */
#define IPV6_UNICAST_HOPS   4
#define IPV6_MULTICAST_IF   9
#define IPV6_MULTICAST_HOPS 10
#define IPV6_MULTICAST_LOOP 11
#define IPV6_JOIN_GROUP     12
#define IPV6_LEAVE_GROUP    13
#define IPV6_V6ONLY         27

#define INADDR_ANY        0x00000000UL
#define INADDR_BROADCAST  0xffffffffUL
#define INADDR_LOOPBACK   0x7f000001UL
#define INADDR_NONE       0xffffffffUL

struct in_addr {
    u_long s_addr;
};

struct sockaddr_in {
    short          sin_family;
    u_short        sin_port;
    struct in_addr sin_addr;
    char           sin_zero[8];
};

/* IP_ADD_MEMBERSHIP / IP_DROP_MEMBERSHIP's value. */
struct ip_mreq {
    struct in_addr imr_multiaddr;
    struct in_addr imr_interface;
};

u_long APIENTRY htonl(u_long x);
u_short APIENTRY htons(u_short x);
u_long APIENTRY ntohl(u_long x);
u_short APIENTRY ntohs(u_short x);
u_short APIENTRY bswap(u_short x);
u_long APIENTRY lswap(u_long x);

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NETINET_IN_H */
