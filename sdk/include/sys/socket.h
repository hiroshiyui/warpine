/* SPDX-License-Identifier: GPL-3.0-or-later */
/* sys/socket.h - the socket calls of OS/2's TCP/IP 4.0 (SO32DLL; IBM's
 * TCP/IP Programming Reference), for GCC and clang. BSD 4.3 layouts: a
 * sockaddr begins with a 16-bit family. Option values are OS/2's BSD
 * numbering, which Warpine translates (tcpip.rs).
 *
 * WE programs (-m64) get the POSIX interface instead, from TCPIP64
 * (ADR-0181): the same names, bound to its imports (tcpip64_socket …),
 * the same values and layouts, socklen_t lengths, -1 on an error with
 * sock_errno() giving errno.h's E* number. */
#ifndef WARPINE_SYS_SOCKET_H
#define WARPINE_SYS_SOCKET_H

#include <stddef.h>
#include <types.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SOCK_STREAM    1
#define SOCK_DGRAM     2
#define SOCK_RAW       3

#define AF_UNSPEC      0
#define AF_UNIX        1   /* socketpair's: two ends in one process */
#define AF_INET        2
#define PF_UNSPEC      AF_UNSPEC
#define PF_UNIX        AF_UNIX
#define PF_INET        AF_INET
/* IPv6, Warpine's extension (ADR-0181): Open Watcom's sys/socket.h's
 * value (BSD's). */
#define AF_INET6       24
#define PF_INET6       AF_INET6

/* A socket address's length (RFC 3493), and its family. */
typedef unsigned int socklen_t;
typedef unsigned short sa_family_t;

/* shutdown's how. */
#define SHUT_RD   0
#define SHUT_WR   1
#define SHUT_RDWR 2

#define SOL_SOCKET     0xffff

#define SO_DEBUG       0x0001
#define SO_ACCEPTCONN  0x0002
#define SO_REUSEADDR   0x0004
#define SO_KEEPALIVE   0x0008
#define SO_DONTROUTE   0x0010
#define SO_BROADCAST   0x0020
#define SO_LINGER      0x0080
#define SO_OOBINLINE   0x0100
#define SO_SNDBUF      0x1001
#define SO_RCVBUF      0x1002
#define SO_SNDLOWAT    0x1003
#define SO_RCVLOWAT    0x1004
#define SO_SNDTIMEO    0x1005
#define SO_RCVTIMEO    0x1006
#define SO_ERROR       0x1007
#define SO_TYPE        0x1008

#define MSG_OOB        0x1
#define MSG_PEEK       0x2
#define MSG_DONTROUTE  0x4
#define MSG_WAITALL    0x80
#define MSG_DONTWAIT   0x100
#define MSG_CLOSE      0x800   /* send_file: close the socket after */

#define SOMAXCONN      5

struct sockaddr {
    u_short sa_family;
    char    sa_data[14];
};

/* RFC 3493 §3.10: room for any address, aligned for each. */
struct sockaddr_storage {
    u_short ss_family;
    char    __ss_pad1[6];
    long long __ss_align;
    char    __ss_pad2[112];
};

struct linger {
    int l_onoff;
    int l_linger;
};

#if defined(__x86_64__)
#ifndef WARPINE_SSIZE_T
#define WARPINE_SSIZE_T
typedef long ssize_t;
#endif
int APIENTRY socket(int domain, int type, int protocol) OS2_IMPORT(tcpip64_socket);
int APIENTRY bind(int s, const struct sockaddr *addr, socklen_t len) OS2_IMPORT(tcpip64_bind);
int APIENTRY connect(int s, const struct sockaddr *addr, socklen_t len) OS2_IMPORT(tcpip64_connect);
int APIENTRY listen(int s, int backlog) OS2_IMPORT(tcpip64_listen);
int APIENTRY accept(int s, struct sockaddr *addr, socklen_t *len) OS2_IMPORT(tcpip64_accept);
ssize_t APIENTRY send(int s, const void *buf, size_t len, int flags) OS2_IMPORT(tcpip64_send);
ssize_t APIENTRY recv(int s, void *buf, size_t len, int flags) OS2_IMPORT(tcpip64_recv);
ssize_t APIENTRY sendto(int s, const void *buf, size_t len, int flags, const struct sockaddr *to, socklen_t tolen) OS2_IMPORT(tcpip64_sendto);
ssize_t APIENTRY recvfrom(int s, void *buf, size_t len, int flags, struct sockaddr *from, socklen_t *fromlen) OS2_IMPORT(tcpip64_recvfrom);
int APIENTRY shutdown(int s, int how) OS2_IMPORT(tcpip64_shutdown);
int APIENTRY getsockname(int s, struct sockaddr *addr, socklen_t *len) OS2_IMPORT(tcpip64_getsockname);
int APIENTRY getpeername(int s, struct sockaddr *addr, socklen_t *len) OS2_IMPORT(tcpip64_getpeername);
int APIENTRY getsockopt(int s, int level, int optname, void *optval, socklen_t *optlen) OS2_IMPORT(tcpip64_getsockopt);
int APIENTRY setsockopt(int s, int level, int optname, const void *optval, socklen_t optlen) OS2_IMPORT(tcpip64_setsockopt);
/* fd_set is <types.h>'s count and socket numbers; struct timeval two longs. */
int APIENTRY select(int nfds, fd_set *readfds, fd_set *writefds, fd_set *exceptfds, struct timeval *timeout) OS2_IMPORT(tcpip64_select);
/* The last failed call's error, an errno.h E* number (EWOULDBLOCK …). */
int APIENTRY sock_errno(void) OS2_IMPORT(tcpip64_sock_errno);
#else
int APIENTRY accept(int s, struct sockaddr *name, int *namelen);
int APIENTRY bind(int s, struct sockaddr *name, int namelen);
int APIENTRY connect(int s, struct sockaddr *name, int namelen);
u_long APIENTRY gethostid(void);
int APIENTRY getpeername(int s, struct sockaddr *name, int *namelen);
int APIENTRY getsockname(int s, struct sockaddr *name, int *namelen);
int APIENTRY getsockopt(int s, int level, int optname, char *optval, int *optlen);
int APIENTRY listen(int s, int backlog);
int APIENTRY recv(int s, char *buf, int len, int flags);
int APIENTRY recvfrom(int s, char *buf, int len, int flags, struct sockaddr *name, int *namelen);
/* The OS/2 form: s holds noreads, then nowrites, then noexcepts socket
 * numbers; timeout in milliseconds (0: no wait, -1: none); those not
 * ready become -1 when one is. */
int APIENTRY os2_select(int *s, int noreads, int nowrites, int noexcepts, long timeout);
int APIENTRY select(int nfds, fd_set *readfds, fd_set *writefds, fd_set *exceptfds, struct timeval *timeout);
int APIENTRY send(int s, char *msg, int len, int flags);
int APIENTRY sendto(int s, char *msg, int len, int flags, struct sockaddr *to, int tolen);
int APIENTRY setsockopt(int s, int level, int optname, char *optval, int optlen);
int APIENTRY shutdown(int s, int how);
int APIENTRY socket(int domain, int type, int protocol);
int APIENTRY soclose(int s);
/* A thread blocked on s, or the next waiting call or select on it, ends
 * with SOCEINTR. */
int APIENTRY so_cancel(int s);
/* The process's list of owned sockets (1 done, 0 not). */
int APIENTRY addsockettolist(int s);
int APIENTRY removesocketfromlist(int s);
int APIENTRY sock_errno(void);
void APIENTRY psock_errno(char *s);
int APIENTRY sock_init(void);

/* What only TCPIP32 has, TCP/IP 4.1's module (ADR-0182): its calls take the
 * sockets of those above. */

/* What send_file sends: a header, file_bytes of the file from file_offset
 * (-1: to its end), a trailer. It brings the members up to date as it goes. */
struct sf_parms {
    void  *header_data;
    size_t header_length;
    int    file_handle;
    size_t file_size;
    int    file_offset;
    size_t file_bytes;
    void  *trailer_data;
    size_t trailer_length;
    size_t bytes_sent;
};
/* 0: all sent; 1: interrupted, call it again; -1: an error. */
int APIENTRY send_file(int *s, struct sf_parms *parms, int flags) OS2_IMPORT(tcpip32_send_file);
/* accept, then recv on the new socket, which *accepted (-1 before) gets. */
int APIENTRY accept_and_recv(long s, long *accepted, struct sockaddr *name, long *namelen, struct sockaddr *local, long *locallen, caddr_t buf, size_t len) OS2_IMPORT(tcpip32_accept_and_recv);
int APIENTRY socketpair(int domain, int type, int protocol, int *sv) OS2_IMPORT(tcpip32_socketpair);
/* A SOCE* number's text, which the next call overwrites. */
char * APIENTRY sock_strerror(int error) OS2_IMPORT(tcpip32_sock_strerror);
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_SYS_SOCKET_H */
