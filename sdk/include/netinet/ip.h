/* SPDX-License-Identifier: GPL-3.0-or-later */
/* netinet/ip.h - the IPv4 header (RFC 791; 4.3BSD names and layout, as
 * OS/2 TCP/IP 4.0 has them), for GCC and clang. A raw socket's receive
 * starts with one (ADR-0152). */
#ifndef WARPINE_NETINET_IP_H
#define WARPINE_NETINET_IP_H

#include <netinet/in.h>
#include <netinet/in_systm.h>

#define IPVERSION 4

struct ip {
    u_char  ip_hl:4,       /* header length in 32-bit words */
            ip_v:4;        /* version */
    u_char  ip_tos;        /* type of service */
    short   ip_len;        /* total length */
    u_short ip_id;         /* identification */
    short   ip_off;        /* fragment offset field */
    u_char  ip_ttl;        /* time to live */
    u_char  ip_p;          /* protocol */
    u_short ip_sum;        /* checksum */
    struct in_addr ip_src, ip_dst;
};

#define IP_DF      0x4000  /* don't fragment */
#define IP_MF      0x2000  /* more fragments */
#define IP_MAXPACKET 65535

#endif
