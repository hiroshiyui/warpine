/* SPDX-License-Identifier: GPL-3.0-or-later */
/* errno.h - Warpine's small C runtime (ADR-0096, ADR-0098). errno is per
 * thread: a word of OS/2 thread-local memory, which every thread starts
 * with at zero. */
#ifndef WARPINE_ERRNO_H
#define WARPINE_ERRNO_H

#ifdef __cplusplus
extern "C" {
#endif

int *__errno_location(void) __attribute__((__const__));
#define errno (*__errno_location())

#define EPERM    1
#define ENOENT   2
#define EINTR    4
#define EIO      5
#define ENOEXEC  8
#define EBADF    9
#define EAGAIN  11
#define ENOMEM  12
#define EACCES  13
#define EBUSY   16
#define EEXIST  17
#define EXDEV   18
#define ENOTDIR 20
#define EISDIR  21
#define EINVAL  22
#define EMFILE  24
#define ENOSPC  28
#define ESPIPE  29
#define EROFS   30
#define EPIPE   32
#define EDOM    33
#define ERANGE  34
#define ENAMETOOLONG 63
#define EOVERFLOW    84

#if defined(__x86_64__)
/* WE: the socket errors TCPIP64's sock_errno() gives (ADR-0181), BSD's
 * numbers (EAGAIN keeps the runtime's 11; a socket that would block is
 * EWOULDBLOCK). */
#define ENXIO           6
#define EFAULT          14
#define ENFILE          23
#define EWOULDBLOCK     35
#define EINPROGRESS     36
#define EALREADY        37
#define ENOTSOCK        38
#define EDESTADDRREQ    39
#define EMSGSIZE        40
#define EPROTOTYPE      41
#define ENOPROTOOPT     42
#define EPROTONOSUPPORT 43
#define ESOCKTNOSUPPORT 44
#define EOPNOTSUPP      45
#define EPFNOSUPPORT    46
#define EAFNOSUPPORT    47
#define EADDRINUSE      48
#define EADDRNOTAVAIL   49
#define ENETDOWN        50
#define ENETUNREACH     51
#define ENETRESET       52
#define ECONNABORTED    53
#define ECONNRESET      54
#define ENOBUFS         55
#define EISCONN         56
#define ENOTCONN        57
#define ESHUTDOWN       58
#define ETIMEDOUT       60
#define ECONNREFUSED    61
#define EHOSTDOWN       64
#define EHOSTUNREACH    65
#endif

#ifdef __cplusplus
}
#endif

#endif
