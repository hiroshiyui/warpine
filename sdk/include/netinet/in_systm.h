/* SPDX-License-Identifier: GPL-3.0-or-later */
/* netinet/in_systm.h - network-order integer types (4.3BSD names, as OS/2
 * TCP/IP 4.0 has them), for GCC and clang. */
#ifndef WARPINE_NETINET_IN_SYSTM_H
#define WARPINE_NETINET_IN_SYSTM_H

#include <types.h>

typedef u_short n_short;   /* a short in network order */
/* 32 bits on the wire, so in both program kinds (u_long is 64-bit in a WE
 * program). */
typedef u_int   n_long;    /* a long in network order */
typedef u_int   n_time;    /* milliseconds since midnight UT, network order */

#endif
