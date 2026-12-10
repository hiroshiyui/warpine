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
#define IPPROTO_ICMPV6 58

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

/* An IPv4 address: 32 bits in both program kinds (u_long is 64-bit in a
 * WE program's LP64). */
#if defined(__x86_64__)
typedef unsigned int in_addr_t;
#else
typedef u_long in_addr_t;
#endif
typedef u_short in_port_t;

struct in_addr {
    in_addr_t s_addr;
};

struct sockaddr_in {
    short          sin_family;
    u_short        sin_port;
    struct in_addr sin_addr;
    char           sin_zero[8];
};

/* IPv6 (RFC 3493 §3.2-3.3), Warpine's extension of TCP/IP 4.0 (ADR-0181):
 * sockaddr_in6 in the SDK's BSD 4.3 layout, a 16-bit family (AF_INET6). */
#define INET_ADDRSTRLEN  16
#define INET6_ADDRSTRLEN 46

struct in6_addr {
    union {
        u_char  __u6_addr8[16];
        u_short __u6_addr16[8];
        u_int   __u6_addr32[4];
    } __u6_addr;
};
#define s6_addr __u6_addr.__u6_addr8

struct sockaddr_in6 {
    u_short         sin6_family;
    u_short         sin6_port;
    u_int           sin6_flowinfo;
    struct in6_addr sin6_addr;
    u_int           sin6_scope_id;
};

/* IPV6_JOIN_GROUP / IPV6_LEAVE_GROUP's value. */
struct ipv6_mreq {
    struct in6_addr ipv6mr_multiaddr;
    u_int           ipv6mr_interface;
};

#define IN6ADDR_ANY_INIT      {{{ 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 }}}
#define IN6ADDR_LOOPBACK_INIT {{{ 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1 }}}
/* In the SDK's C runtime (in6addr.c). */
extern const struct in6_addr in6addr_any;
extern const struct in6_addr in6addr_loopback;

#define IN6_IS_ADDR_UNSPECIFIED(a) \
    ((a)->__u6_addr.__u6_addr32[0] == 0 && (a)->__u6_addr.__u6_addr32[1] == 0 && \
     (a)->__u6_addr.__u6_addr32[2] == 0 && (a)->__u6_addr.__u6_addr32[3] == 0)
#define IN6_IS_ADDR_LOOPBACK(a) \
    ((a)->__u6_addr.__u6_addr32[0] == 0 && (a)->__u6_addr.__u6_addr32[1] == 0 && \
     (a)->__u6_addr.__u6_addr32[2] == 0 && (a)->s6_addr[15] == 1 && (a)->s6_addr[14] == 0 && \
     (a)->s6_addr[13] == 0 && (a)->s6_addr[12] == 0)
#define IN6_IS_ADDR_V4MAPPED(a) \
    ((a)->__u6_addr.__u6_addr32[0] == 0 && (a)->__u6_addr.__u6_addr32[1] == 0 && \
     (a)->__u6_addr.__u6_addr16[4] == 0 && (a)->__u6_addr.__u6_addr16[5] == 0xffff)
#define IN6_IS_ADDR_LINKLOCAL(a) ((a)->s6_addr[0] == 0xfe && ((a)->s6_addr[1] & 0xc0) == 0x80)
#define IN6_IS_ADDR_MULTICAST(a) ((a)->s6_addr[0] == 0xff)

/* IP_ADD_MEMBERSHIP / IP_DROP_MEMBERSHIP's value. */
struct ip_mreq {
    struct in_addr imr_multiaddr;
    struct in_addr imr_interface;
};

#if defined(__x86_64__)
/* WE: byte order inline (TCP32DLL is not WE programs' module). */
static __inline__ in_addr_t htonl(in_addr_t x) { return __builtin_bswap32(x); }
static __inline__ in_port_t htons(in_port_t x) { return __builtin_bswap16(x); }
static __inline__ in_addr_t ntohl(in_addr_t x) { return __builtin_bswap32(x); }
static __inline__ in_port_t ntohs(in_port_t x) { return __builtin_bswap16(x); }
#else
u_long APIENTRY htonl(u_long x);
u_short APIENTRY htons(u_short x);
u_long APIENTRY ntohl(u_long x);
u_short APIENTRY ntohs(u_short x);
u_short APIENTRY bswap(u_short x);
u_long APIENTRY lswap(u_long x);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NETINET_IN_H */
