/* SPDX-License-Identifier: GPL-3.0-or-later */
/* in6addr.c - RFC 3493 §3.8's in6addr_any and in6addr_loopback
 * (<netinet/in.h>, ADR-0181). */
#include <types.h>
#include <netinet/in.h>

const struct in6_addr in6addr_any = IN6ADDR_ANY_INIT;
const struct in6_addr in6addr_loopback = IN6ADDR_LOOPBACK_INIT;
