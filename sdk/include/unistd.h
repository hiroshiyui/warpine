/* SPDX-License-Identifier: GPL-3.0-or-later */
/* unistd.h - what WE programs' sockets take from it (TCPIP64, ADR-0181):
 * close, for a socket, and gethostname. A 32-bit program closes a socket
 * with soclose and finds gethostname in <netdb.h>. */
#ifndef WARPINE_UNISTD_H
#define WARPINE_UNISTD_H

#include <os2/os2def.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__x86_64__)
#include <stddef.h>
int APIENTRY close(int fd) OS2_IMPORT(tcpip64_close);
int APIENTRY gethostname(char *name, size_t len) OS2_IMPORT(tcpip64_gethostname);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_UNISTD_H */
