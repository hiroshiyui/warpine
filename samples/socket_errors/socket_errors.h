/* SPDX-License-Identifier: GPL-3.0-or-later */
/* socket_errors.h - what the parts of socket_errors share. */
#ifndef SOCKET_ERRORS_H
#define SOCKET_ERRORS_H

#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <types.h>
#include <sys/socket.h>
#include <sys/ioctl.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <net/if.h>
#include <netdb.h>
#ifndef __x86_64__
#include <resolv.h>
#endif
#ifdef __x86_64__
#include <errno.h>
#include <poll.h>
#include <unistd.h>
#define ERRORS    "E"
#define CALLS     "tcpip64_"
#define CODE(error) E##error
#define soclose   close
typedef socklen_t LENGTH;
#else
#include <nerrno.h>
#include <sys/uio.h>
#define ERRORS    "SOCE"
#define CALLS     ""
#define CODE(error) SOCE##error
typedef int LENGTH;
#endif

/* One error provoked: "ok   CALL ERROR: when", or a FAIL line with what the
 * call left instead. The test holds the ok lines against
 * targets/call_errors.toml. */
void shows(const char *calls, const char *call, const char *errors, const char *error, long want, long got, const char *when);
/* What has to work for the next errors to be provoked. */
void needs(const char *what, int worked);

/* What `sock_errno` gives after a call that answered `rc`; 0 when it did
 * not fail with -1 (`failed`) or NULL (`no`). */
long failed(long rc);
long no(const void *answer);

/* A call both widths have, under its name, its errors under theirs: a
 * bad number is SOCENOTSOCK, and EBADF for WE. */
#define S(call, error, when, rc) shows(CALLS, #call, ERRORS, #error, CODE(error), failed(rc), when)
#define P(call, error, when, rc) shows(CALLS, #call, ERRORS, #error, CODE(error), no(rc), when)
#ifdef __x86_64__
#define BAD(call, rc) S(call, BADF, "no such socket", rc)
#else
#define BAD(call, rc) S(call, NOTSOCK, "no such socket", rc)
/* A call TCPIP32 adds: the SDK has no header for them. */
#define T(call, error, when, rc) shows("tcpip32_", #call, ERRORS, #error, CODE(error), failed(rc), when)
#define TP(call, error, when, rc) shows("tcpip32_", #call, ERRORS, #error, CODE(error), no(rc), when)
#define TBAD(call, rc) T(call, NOTSOCK, "no such socket", rc)
int APIENTRY accept_and_recv(int s, int *new_s, struct sockaddr *peer, int *peer_len, struct sockaddr *local, int *local_len,
                             void *buf, int len) OS2_IMPORT(tcpip32_accept_and_recv);
struct sf_parms {
    void   *header_data;
    size_t  header_length;
    int     file_handle;
    size_t  file_size;
    int     file_offset;
    size_t  file_bytes;
    void   *trailer_data;
    size_t  trailer_length;
    size_t  bytes_sent;
};
int APIENTRY send_file(int *s, struct sf_parms *parms, int flags) OS2_IMPORT(tcpip32_send_file);
int APIENTRY socketpair(int domain, int type, int protocol, int *pair) OS2_IMPORT(tcpip32_socketpair);
int APIENTRY os2_ioctl(int s, unsigned long cmd, char *data, int len) OS2_IMPORT(tcpip32_os2_ioctl);
struct hostent * APIENTRY gethostbyname2(const char *name, int af) OS2_IMPORT(tcpip32_gethostbyname2);
char * APIENTRY inet_neta(unsigned long src, char *dst, size_t size) OS2_IMPORT(tcpip32_inet_neta);
char * APIENTRY inet_net_ntop(int af, const void *src, int bits, char *dst, size_t size) OS2_IMPORT(tcpip32_inet_net_ntop);
int APIENTRY inet_net_pton(int af, const char *src, void *dst, size_t size) OS2_IMPORT(tcpip32_inet_net_pton);
char * APIENTRY inet_nsap_ntoa(int len, const unsigned char *binary, char *ascii) OS2_IMPORT(tcpip32_inet_nsap_ntoa);
int APIENTRY bsdselect(int nfds, unsigned long *r, unsigned long *w, unsigned long *e, struct timeval *t) OS2_IMPORT(bsdselect);
#endif

/* An address no program has memory at, and a number of no socket. */
#define NOWHERE ((void *)0xE0000000UL)
#define NO_SOCKET 1999

/* `port` (in the network's order) of the address `ip`. */
struct sockaddr *at(const char *ip, u_short port);
#define AT(ip, port) at(ip, port), sizeof(struct sockaddr_in)
/* An address of no internet family. */
struct sockaddr *elsewhere(void);
/* The port socket `s` is bound to. */
u_short port_of(int s);
/* A socket of `type`, bound to this machine's own address; `bound` for a
 * stream that listens, with room for `backlog` connections. */
int bound(int type);
int listener(int backlog);
/* Two streams that are connected. */
void connected(int pair[2]);
void blocking(int s, int on);
/* A non-blocking stream that is connecting: its listener's (`*full`) queue
 * is full, so that nothing answers it. */
int connecting(int *full, int more[2]);
/* Send on `s`, which does not block, until there is no room. */
void fill(int s);

void streams(void);
void datagrams(void);
void modes(void);
void names(void);
/* What `names` starts another program of this one for. */
void unanswered(void);

#endif
