/* SPDX-License-Identifier: GPL-3.0-or-later */
/* netdb.h - host, service and protocol lookup (OS/2 TCP/IP 4.0,
 * TCP32DLL), for GCC and clang. The structures returned are the
 * process's, overwritten by the next call. */
#ifndef WARPINE_NETDB_H
#define WARPINE_NETDB_H

#include <types.h>
#include <sys/socket.h>

#ifdef __cplusplus
extern "C" {
#endif

#if !defined(__x86_64__)
/* TCP/IP 4.0's records hold 32-bit pointers: not for WE programs, which
 * use getaddrinfo (ADR-0181). */
struct hostent {
    char  *h_name;
    char **h_aliases;
    int    h_addrtype;
    int    h_length;
    char **h_addr_list;
#define h_addr h_addr_list[0]
};

struct servent {
    char  *s_name;
    char **s_aliases;
    int    s_port;
    char  *s_proto;
};

struct protoent {
    char  *p_name;
    char **p_aliases;
    int    p_proto;
};

struct netent {
    char         *n_name;
    char        **n_aliases;
    int           n_addrtype;
    unsigned long n_net;
};

struct hostent * APIENTRY gethostbyname(char *name);
struct hostent * APIENTRY gethostbyaddr(char *addr, int len, int type);
int APIENTRY gethostname(char *name, int namelen);
struct servent * APIENTRY getservbyname(char *name, char *proto);
struct servent * APIENTRY getservbyport(int port, char *proto);
struct protoent * APIENTRY getprotobyname(char *name);
struct protoent * APIENTRY getprotobynumber(int proto);
void APIENTRY setprotoent(int stayopen);
struct protoent * APIENTRY getprotoent(void);
void APIENTRY endprotoent(void);
void APIENTRY setservent(int stayopen);
struct servent * APIENTRY getservent(void);
void APIENTRY endservent(void);
void APIENTRY sethostent(int stayopen);
struct hostent * APIENTRY gethostent(void);
void APIENTRY endhostent(void);
void APIENTRY setnetent(int stayopen);
struct netent * APIENTRY getnetent(void);
void APIENTRY endnetent(void);
struct netent * APIENTRY getnetbyname(char *name);
struct netent * APIENTRY getnetbyaddr(unsigned long net, int type);

/* The resolver's last error. */
int APIENTRY tcp_h_errno(void);

/* What only TCPIP32 has, TCP/IP 4.1's module (ADR-0182). */
/* gethostbyname for AF_INET, or a name's AF_INET6 addresses. */
struct hostent * APIENTRY gethostbyname2(const char *name, int af) OS2_IMPORT(tcpip32_gethostbyname2);
/* The last error's text on standard error, after "s: "; an error's text. */
void APIENTRY herror(const char *s) OS2_IMPORT(tcpip32_herror);
const char * APIENTRY hstrerror(int error) OS2_IMPORT(tcpip32_hstrerror);
/* The calling thread's own place for the last error. */
int * APIENTRY tcp_h_errno1(void) OS2_IMPORT(tcpip32_tcp_h_errno1);
#endif

/* RFC 3493 §6.1-6.4: Warpine's extension, TCP32DLL's own ordinals; the
 * AI_*, NI_* and EAI_* values are BSD's (ADR-0181). The addresses are
 * sockaddr_in / sockaddr_in6; freeaddrinfo gives the chain back. */
struct addrinfo {
    int              ai_flags;
    int              ai_family;
    int              ai_socktype;
    int              ai_protocol;
    socklen_t        ai_addrlen;
    char            *ai_canonname;
    struct sockaddr *ai_addr;
    struct addrinfo *ai_next;
};

#define AI_PASSIVE     0x1
#define AI_CANONNAME   0x2
#define AI_NUMERICHOST 0x4
#define AI_NUMERICSERV 0x8
#define AI_ALL         0x100
#define AI_ADDRCONFIG  0x400
#define AI_V4MAPPED    0x800

#define NI_NOFQDN      0x1
#define NI_NUMERICHOST 0x2
#define NI_NAMEREQD    0x4
#define NI_NUMERICSERV 0x8
#define NI_DGRAM       0x10
#define NI_MAXHOST     1025
#define NI_MAXSERV     32

#define EAI_AGAIN      2
#define EAI_BADFLAGS   3
#define EAI_FAIL       4
#define EAI_FAMILY     5
#define EAI_MEMORY     6
#define EAI_NONAME     8
#define EAI_SERVICE    9
#define EAI_SOCKTYPE   10
#define EAI_SYSTEM     11
#define EAI_OVERFLOW   14

#if defined(__x86_64__)
/* WE: TCPIP64's (ADR-0181); the records' pointers are 8 bytes. */
int APIENTRY getaddrinfo(const char *node, const char *service, const struct addrinfo *hints, struct addrinfo **res) OS2_IMPORT(tcpip64_getaddrinfo);
void APIENTRY freeaddrinfo(struct addrinfo *ai) OS2_IMPORT(tcpip64_freeaddrinfo);
int APIENTRY getnameinfo(const struct sockaddr *sa, socklen_t salen, char *host, socklen_t hostlen, char *serv, socklen_t servlen, int flags) OS2_IMPORT(tcpip64_getnameinfo);
const char * APIENTRY gai_strerror(int ecode) OS2_IMPORT(tcpip64_gai_strerror);
#else
int APIENTRY getaddrinfo(const char *node, const char *service, const struct addrinfo *hints, struct addrinfo **res);
void APIENTRY freeaddrinfo(struct addrinfo *ai);
int APIENTRY getnameinfo(const struct sockaddr *sa, socklen_t salen, char *host, socklen_t hostlen,
                         char *serv, socklen_t servlen, int flags);
const char * APIENTRY gai_strerror(int ecode);
#endif
#ifndef __x86_64__
#define h_errno (tcp_h_errno())   /* TCP32DLL's; TCPIP64 has none */
#endif
#define NETDB_INTERNAL (-1)      /* see sock_errno() */
#define NETDB_SUCCESS  0
#define HOST_NOT_FOUND 1
#define TRY_AGAIN      2
#define NO_RECOVERY    3
#define NO_DATA        4
#define NO_ADDRESS     NO_DATA   /* 4.3BSD's name for it */

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NETDB_H */
