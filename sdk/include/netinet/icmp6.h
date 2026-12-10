/* SPDX-License-Identifier: GPL-3.0-or-later */
/* netinet/icmp6.h - the ICMPv6 header (RFC 3542 §2.2) and its echo types
 * (RFC 4443 §4), for a raw ICMPv6 socket (socket(AF_INET6, SOCK_RAW,
 * IPPROTO_ICMPV6)): it sends and receives the message without an IPv6
 * header, and the kernel fills in the checksum (ADR-0181). */
#ifndef WARPINE_NETINET_ICMP6_H
#define WARPINE_NETINET_ICMP6_H

#include <types.h>

#ifdef __cplusplus
extern "C" {
#endif

struct icmp6_hdr {
    u_char  icmp6_type;
    u_char  icmp6_code;
    u_short icmp6_cksum;
    union {
        u_int   icmp6_un_data32[1];
        u_short icmp6_un_data16[2];
        u_char  icmp6_un_data8[4];
    } icmp6_dataun;
};
#define icmp6_id  icmp6_dataun.icmp6_un_data16[0]
#define icmp6_seq icmp6_dataun.icmp6_un_data16[1]

#define ICMP6_ECHO_REQUEST 128
#define ICMP6_ECHO_REPLY   129

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NETINET_ICMP6_H */
