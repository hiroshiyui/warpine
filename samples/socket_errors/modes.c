/* SPDX-License-Identifier: GPL-3.0-or-later */
/* modes.c - sockets' options and requests, and waiting for several. */
#include <string.h>
#include "socket_errors.h"

#ifdef __x86_64__
#define REQUEST(s, cmd, data) ioctl(s, cmd, data)
#else
#define REQUEST(s, cmd, data) ioctl(s, (int)(cmd), (char *)(data), sizeof *(data))
#endif

static void options(void)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0), value = 1;
    LENGTH len = sizeof value;
    struct ip_mreq group;
    struct timeval never = { -1, 0 };

    BAD(setsockopt, setsockopt(NO_SOCKET, SOL_SOCKET, SO_BROADCAST, (char *)&value, sizeof value));
    S(setsockopt, FAULT, "no memory at the value", setsockopt(s, SOL_SOCKET, SO_BROADCAST, NOWHERE, sizeof value));
    S(setsockopt, NOPROTOOPT, "a level that is none", setsockopt(s, 999, 1, (char *)&value, sizeof value));
    S(setsockopt, NOPROTOOPT, "an option that is none", setsockopt(s, SOL_SOCKET, 0x7777, (char *)&value, sizeof value));
    S(setsockopt, INVAL, "a value of 1 byte", setsockopt(s, SOL_SOCKET, SO_BROADCAST, (char *)&value, 1));
    S(setsockopt, INVAL, "a time below 0", setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (char *)&never, sizeof never));
    memset(&group, 0, sizeof group);
    inet_pton(AF_INET, "224.0.1.99", &group.imr_multiaddr);
    inet_pton(AF_INET, "127.0.0.1", &group.imr_interface);
    S(setsockopt, ADDRNOTAVAIL, "a group it is not in", setsockopt(s, IPPROTO_IP, IP_DROP_MEMBERSHIP, (char *)&group, sizeof group));
    needs("a group", setsockopt(s, IPPROTO_IP, IP_ADD_MEMBERSHIP, (char *)&group, sizeof group) == 0);
    S(setsockopt, ADDRINUSE, "a group it is in", setsockopt(s, IPPROTO_IP, IP_ADD_MEMBERSHIP, (char *)&group, sizeof group));

    BAD(getsockopt, getsockopt(NO_SOCKET, SOL_SOCKET, SO_TYPE, (char *)&value, &len));
    S(getsockopt, FAULT, "no memory for the value", getsockopt(s, SOL_SOCKET, SO_TYPE, NOWHERE, &len));
    S(getsockopt, FAULT, "no memory for its length", getsockopt(s, SOL_SOCKET, SO_TYPE, (char *)&value, NOWHERE));
    S(getsockopt, NOPROTOOPT, "an option that is none", getsockopt(s, SOL_SOCKET, 0x7777, (char *)&value, &len));
    soclose(s);
}

/* This machine's own interface, by its address. */
static void own_interface(int s, char name[IFNAMSIZ])
{
    static struct ifreq all[64];
    struct ifconf list;
    size_t i;
    list.ifc_len = sizeof all;
    list.ifc_buf = (char *)all;
    needs("the interfaces", REQUEST(s, SIOCGIFCONF, &list) == 0);
    for (i = 0; i < (size_t)list.ifc_len / sizeof all[0]; i++) {
        struct sockaddr_in *address = (struct sockaddr_in *)&all[i].ifr_addr;
        if (*(unsigned char *)&address->sin_addr == 127) { memcpy(name, all[i].ifr_name, IFNAMSIZ); return; }
    }
    needs("an interface of 127.0.0.1", 0);
}

static void requests(void)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0), value = 0;
    struct ifreq one;
    struct ifconf list;

    BAD(ioctl, REQUEST(NO_SOCKET, FIONREAD, &value));
    S(ioctl, FAULT, "no memory at the data", REQUEST(s, FIONBIO, (int *)NOWHERE));
    S(ioctl, INVAL, "a request that is none", REQUEST(s, 0x12345678UL, &value));
    list.ifc_len = -1;
    list.ifc_buf = (char *)&one;
    S(ioctl, INVAL, "a list with a length below 0", REQUEST(s, SIOCGIFCONF, &list));
    memset(&one, 0, sizeof one);
    strcpy(one.ifr_name, "nosuch9");
    S(ioctl, NXIO, "no such interface", REQUEST(s, SIOCGIFADDR, &one));
    own_interface(s, one.ifr_name);
    S(ioctl, ADDRNOTAVAIL, "a broadcast address this machine's own has not", REQUEST(s, SIOCGIFBRDADDR, &one));
#ifndef __x86_64__
    {
        /* The addresses' table, _IOR('n', 49, …), and none. */
        static char table[16384];
        TBAD(os2_ioctl, os2_ioctl(NO_SOCKET, 0x40006E31UL, table, sizeof table));
        T(os2_ioctl, INVAL, "no such table", os2_ioctl(s, 0x40006E7FUL, table, sizeof table));
        T(os2_ioctl, FAULT, "no memory for the table", os2_ioctl(s, 0x40006E31UL, NOWHERE, sizeof table));
    }
#endif
    soclose(s);
}

static void waiting(void)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct timeval soon = { 0, 1000 }, never = { -1, 0 };
    fd_set set;

    needs("bind", bind(s, AT("127.0.0.1", 0)) == 0);
    FD_ZERO(&set);
    FD_SET(NO_SOCKET, &set);
    BAD(select, select(0, &set, NULL, NULL, &soon));
    S(select, FAULT, "no memory at a set", select(0, NOWHERE, NULL, NULL, &soon));
    S(select, FAULT, "no memory at the time", select(0, NULL, NULL, NULL, NOWHERE));
    S(select, INVAL, "a time below 0", select(0, NULL, NULL, NULL, &never));
    set.fd_count = FD_SETSIZE + 1;
    S(select, INVAL, "a set of 65", select(0, &set, NULL, NULL, &soon));
#ifdef __x86_64__
    {
        static struct pollfd many[2049];
        S(poll, FAULT, "no memory at the records", poll(NOWHERE, 1, 0));
        S(poll, INVAL, "2049 records", poll(many, 2049, 0));
    }
#else
    {
        unsigned long mask[2] = { 0, 0 };
        int numbers[2] = { NO_SOCKET, 0 };
        FD_ZERO(&set);
        FD_SET(s, &set);
        so_cancel(s);
        S(select, INTR, "so_cancel", select(0, &set, NULL, NULL, NULL));

        BAD(os2_select, os2_select(numbers, 1, 0, 0, 0));
        S(os2_select, FAULT, "no memory at the numbers", os2_select(NOWHERE, 1, 0, 0, 0));
        S(os2_select, INVAL, "a count below 0", os2_select(numbers, -1, 0, 0, 0));
        S(os2_select, INVAL, "a time below -1", os2_select(numbers, 1, 0, 0, -2));
        numbers[0] = s;
        so_cancel(s);
        S(os2_select, INTR, "so_cancel", os2_select(numbers, 1, 0, 0, -1));

        mask[1] = 1UL << 31;
        BAD(bsdselect, bsdselect(64, mask, NULL, NULL, &soon));
        S(bsdselect, FAULT, "no memory at a mask", bsdselect(64, NOWHERE, NULL, NULL, &soon));
        S(bsdselect, FAULT, "no memory at the time", bsdselect(64, NULL, NULL, NULL, NOWHERE));
        S(bsdselect, INVAL, "2049 bits", bsdselect(2049, NULL, NULL, NULL, &soon));
        S(bsdselect, INVAL, "a time below 0", bsdselect(64, NULL, NULL, NULL, &never));
        mask[1] = 0;
        mask[s / 32] = 1UL << (s % 32);
        so_cancel(s);
        S(bsdselect, INTR, "so_cancel", bsdselect(64, mask, NULL, NULL, NULL));
    }
#endif
    soclose(s);
}

void modes(void)
{
    options();
    requests();
    waiting();
}
