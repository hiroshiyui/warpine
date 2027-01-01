/* SPDX-License-Identifier: GPL-3.0-or-later */
/* sys/ioctl.h - socket ioctl requests (OS/2 TCP/IP 4.0, SO32DLL), for GCC
 * and clang. */
#ifndef WARPINE_SYS_IOCTL_H
#define WARPINE_SYS_IOCTL_H

#include <types.h>

#ifdef __cplusplus
extern "C" {
#endif

#define FIONREAD   0x4004667fUL
#define FIONBIO    0x8004667eUL
#define SIOCATMARK 0x40047307UL

/* The interface list (<net/if.h>'s struct ifreq / ifconf), as Open
 * Watcom's sys/sockio.h numbers it: _IOWR('i', n, …) (ADR-0181). */
#define SIOCGIFFLAGS   0xc0206911UL
#define SIOCGIFADDR    0xc0206921UL
#define SIOCGIFBRDADDR 0xc0206923UL
#define SIOCGIFCONF    0xc0086924UL
#define SIOCGIFNETMASK 0xc0206925UL
/* An interface's MTU (ifr_mtu): Warpine's own number, _IOWR('i', 120, …)
 * (ADR-0181 addendum, unverified; the headers we may use give OS/2's
 * none). */
#define SIOCGIFMTU     0xc0206978UL

#if defined(__x86_64__)
/* WE: FIONBIO, FIONREAD, SIOCATMARK and the interface list with
 * <net/if.h>'s 64-bit records (TCPIP64, ADR-0181 addendum); SIOCGIFCONF's
 * size field differs (a 16-byte struct ifconf), which Warpine does not
 * check. */
int APIENTRY ioctl(int s, unsigned long request, void *argp) OS2_IMPORT(tcpip64_ioctl);
#else
int APIENTRY ioctl(int s, int cmd, char *data, int lendata);

/* The system's network tables, from TCPIP32 (ADR-0182): _IOR('n', n, char).
 * Each fills data, of lendata bytes, with its structure of Open Watcom's
 * <net/if.h>, <netinet/if_ether.h> and <net/route.h>. */
#define SIOSTATRT    0x40016e2dUL   /* the routes */
#define SIOSTATIF    0x40016e30UL   /* the interfaces' counters */
#define SIOSTATAT    0x40016e31UL   /* the interfaces' addresses */
#define SIOSTATARP   0x40016e32UL   /* the ARP table */
#define SIOSTATIF42  0x40016e33UL   /* as SIOSTATIF, for 42 interfaces */
int APIENTRY os2_ioctl(int s, unsigned long cmd, char *data, int lendata) OS2_IMPORT(tcpip32_os2_ioctl);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_SYS_IOCTL_H */
