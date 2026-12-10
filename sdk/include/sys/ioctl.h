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

#if defined(__x86_64__)
/* WE: FIONBIO, FIONREAD and SIOCATMARK (TCPIP64, ADR-0181); not the
 * interface list, whose records hold 32-bit pointers. */
int APIENTRY ioctl(int s, unsigned long request, void *argp) OS2_IMPORT(tcpip64_ioctl);
#else
int APIENTRY ioctl(int s, int cmd, char *data, int lendata);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_SYS_IOCTL_H */
