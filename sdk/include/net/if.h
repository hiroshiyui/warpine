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
/* WE: TCPIP64's (ADR-0181). The interface list's records are 32-bit
 * programs' only. */
unsigned int APIENTRY if_nametoindex(const char *name) OS2_IMPORT(tcpip64_if_nametoindex);
char * APIENTRY if_indextoname(unsigned int index, char *name) OS2_IMPORT(tcpip64_if_indextoname);
#else
#pragma pack(push, 1)
struct ifreq {
    char ifr_name[IFNAMSIZ];
    union {
        struct sockaddr ifru_addr;
        struct sockaddr ifru_broadaddr;
        long            ifru_flags;
    } ifr_ifru;
};
#define ifr_addr      ifr_ifru.ifru_addr
#define ifr_broadaddr ifr_ifru.ifru_broadaddr
#define ifr_flags     ifr_ifru.ifru_flags

struct ifconf {
    long ifc_len;
    union {
        char         *ifcu_buf;
        struct ifreq *ifcu_req;
    } ifc_ifcu;
};
#define ifc_buf ifc_ifcu.ifcu_buf
#define ifc_req ifc_ifcu.ifcu_req
#pragma pack(pop)
#endif

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_NET_IF_H */
