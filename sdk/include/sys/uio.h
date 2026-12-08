/* SPDX-License-Identifier: GPL-3.0-or-later */
/* sys/uio.h - scatter / gather socket I/O (OS/2 TCP/IP 4.0, SO32DLL), for
 * GCC and clang. */
#ifndef WARPINE_SYS_UIO_H
#define WARPINE_SYS_UIO_H

#include <types.h>

#ifdef __cplusplus
extern "C" {
#endif

struct iovec {
    caddr_t iov_base;
    int     iov_len;
};

int APIENTRY readv(int s, struct iovec *iov, int iovcnt);
int APIENTRY writev(int s, struct iovec *iov, int iovcnt);

/* TCP/IP 4.0's message header (BSD 4.3, 24 bytes; 4.21's TCPIP32 adds
 * msg_control and msg_flags): the address, the iovecs, access rights (not
 * supported: send none, none are received). recvmsg / sendmsg move the
 * iovecs past what they received or sent. */
struct msghdr {
    char         *msg_name;
    int           msg_namelen;
    struct iovec *msg_iov;
    int           msg_iovlen;
    char         *msg_accrights;
    int           msg_accrightslen;
};
int APIENTRY recvmsg(int s, struct msghdr *msg, int flags);
int APIENTRY sendmsg(int s, struct msghdr *msg, int flags);

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_SYS_UIO_H */
