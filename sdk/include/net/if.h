/* SPDX-License-Identifier: GPL-3.0-or-later */
/* net/if.h - the interface list's records (SO32DLL's ioctl: SIOCGIFCONF,
 * SIOCGIFADDR …, <sys/ioctl.h>), laid out as Open Watcom's OS/2 net/if.h
 * lays them out, with the SDK's BSD 4.3 struct sockaddr (ADR-0181). */
#ifndef WARPINE_NET_IF_H
#define WARPINE_NET_IF_H

#include <types.h>
#include <sys/socket.h>

#ifdef __cplusplus
extern "C" {
#endif

#define IFNAMSIZ 16

#define IFF_UP          0x1
#define IFF_BROADCAST   0x2
#define IFF_DEBUG       0x4
#define IFF_LOOPBACK    0x8
#define IFF_POINTOPOINT 0x10
#define IFF_RUNNING     0x40
#define IFF_NOARP       0x80
#define IFF_PROMISC     0x100
#define IFF_ALLMULTI    0x200
#define IFF_MULTICAST   0x800

/* RFC 3493 §4: an interface's name and index. */
#define IF_NAMESIZE 16

#if defined(__x86_64__)
/* WE: TCPIP64's (ADR-0181). */
unsigned int APIENTRY if_nametoindex(const char *name) OS2_IMPORT(tcpip64_if_nametoindex);
char * APIENTRY if_indextoname(unsigned int index, char *name) OS2_IMPORT(tcpip64_if_indextoname);
/* The interface list's records laid out for 64-bit code (ADR-0181
 * addendum, Warpine's own): a 32-byte ifreq (its union 8-byte aligned,
 * ifr_flags a long), a 16-byte ifconf (a long length, an 8-byte
 * pointer). */
struct ifreq {
    char ifr_name[IFNAMSIZ];
    union {
        struct sockaddr ifru_addr;
        struct sockaddr ifru_broadaddr;
        long            ifru_flags;
        int             ifru_mtu;
    } ifr_ifru;
};
struct ifconf {
    long ifc_len;
    union {
        char         *ifcu_buf;
        struct ifreq *ifcu_req;
    } ifc_ifcu;
};
#else
#pragma pack(push, 1)
struct ifreq {
    char ifr_name[IFNAMSIZ];
    union {
        struct sockaddr ifru_addr;
        struct sockaddr ifru_broadaddr;
        long            ifru_flags;
        int             ifru_mtu;
    } ifr_ifru;
};

struct ifconf {
    long ifc_len;
    union {
        char         *ifcu_buf;
        struct ifreq *ifcu_req;
    } ifc_ifcu;
};
#pragma pack(pop)
#endif
#define ifr_addr      ifr_ifru.ifru_addr
#define ifr_broadaddr ifr_ifru.ifru_broadaddr
#define ifr_flags     ifr_ifru.ifru_flags
#define ifr_mtu       ifr_ifru.ifru_mtu
#define ifc_buf ifc_ifcu.ifcu_buf
#define ifc_req ifc_ifcu.ifcu_req

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NET_IF_H */
