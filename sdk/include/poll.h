/* SPDX-License-Identifier: GPL-3.0-or-later */
/* poll.h - POSIX poll for WE programs' sockets (TCPIP64, ADR-0181). The
 * descriptors are socket numbers; the event bits are POSIX's. */
#ifndef WARPINE_POLL_H
#define WARPINE_POLL_H

#include <os2/os2def.h>

#ifdef __cplusplus
extern "C" {
#endif

#define POLLIN   0x1
#define POLLPRI  0x2
#define POLLOUT  0x4
#define POLLERR  0x8
#define POLLHUP  0x10
#define POLLNVAL 0x20

typedef unsigned int nfds_t;

struct pollfd {
    int   fd;
    short events;
    short revents;
};

#if defined(__x86_64__)
int APIENTRY poll(struct pollfd *fds, nfds_t nfds, int timeout) OS2_IMPORT(tcpip64_poll);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_POLL_H */
