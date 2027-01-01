/* SPDX-License-Identifier: GPL-3.0-or-later */
/* datagrams.c - sending and receiving them. */
#include <string.h>
#include "socket_errors.h"

/* More than a datagram holds. */
#define TOO_LONG 65536

void datagrams(void)
{
    static char buf[TOO_LONG];
    int s = socket(AF_INET, SOCK_DGRAM, 0), to = bound(SOCK_DGRAM), peer = socket(AF_INET, SOCK_DGRAM, 0);
    u_short port = port_of(to);
    struct sockaddr_in from;
    LENGTH len = sizeof from;

    needs("connect", connect(peer, AT("127.0.0.1", port)) == 0);
    S(send, DESTADDRREQ, "datagrams without an address", send(s, buf, 1, 0));
    S(send, MSGSIZE, "a datagram of 64 KB", send(peer, buf, TOO_LONG, 0));
    S(send, OPNOTSUPP, "MSG_OOB with a datagram", send(peer, buf, 1, MSG_OOB));
    BAD(sendto, sendto(NO_SOCKET, buf, 1, 0, AT("127.0.0.1", port)));
    S(sendto, FAULT, "no memory at the data", sendto(s, NOWHERE, 1, 0, AT("127.0.0.1", port)));
    S(sendto, FAULT, "no memory at the address", sendto(s, buf, 1, 0, NOWHERE, sizeof from));
    S(sendto, INVAL, "an address of 2 bytes", sendto(s, buf, 1, 0, at("127.0.0.1", port), 2));
    S(sendto, INVAL, "port 0", sendto(s, buf, 1, 0, AT("127.0.0.1", 0)));
    S(sendto, AFNOSUPPORT, "another family", sendto(s, buf, 1, 0, elsewhere(), sizeof from));
    S(sendto, DESTADDRREQ, "no address", sendto(s, buf, 1, 0, NULL, 0));
    S(sendto, MSGSIZE, "a datagram of 64 KB", sendto(s, buf, TOO_LONG, 0, AT("127.0.0.1", port)));
    S(sendto, OPNOTSUPP, "MSG_OOB with a datagram", sendto(s, buf, 1, MSG_OOB, AT("127.0.0.1", port)));
    S(sendto, ACCES, "a broadcast address", sendto(s, buf, 1, 0, AT("127.255.255.255", 9)));
#ifndef __x86_64__
    S(sendto, ISCONN, "an address on a connected socket", sendto(peer, buf, 1, 0, AT("127.0.0.1", port)));
#endif
    BAD(recvfrom, recvfrom(NO_SOCKET, buf, 1, 0, NULL, NULL));
    S(recvfrom, FAULT, "no memory for the data", recvfrom(to, NOWHERE, 1, 0, NULL, NULL));
    S(recvfrom, FAULT, "no memory for the address", recvfrom(to, buf, 1, 0, NOWHERE, &len));
    S(recvfrom, FAULT, "no memory for its length", recvfrom(to, buf, 1, 0, (struct sockaddr *)&from, NOWHERE));
#ifndef __x86_64__
    {
        struct iovec one = { buf, 1 }, all = { buf, TOO_LONG };
        struct msghdr msg;
        memset(&msg, 0, sizeof msg);
        msg.msg_iov = &one;
        msg.msg_iovlen = 1;
        S(writev, DESTADDRREQ, "datagrams without an address", writev(s, &one, 1));
        S(writev, MSGSIZE, "a datagram of 64 KB", writev(peer, &all, 1));
        S(sendmsg, DESTADDRREQ, "no address", sendmsg(s, &msg, 0));
        S(sendmsg, OPNOTSUPP, "MSG_OOB with a datagram", sendmsg(peer, &msg, MSG_OOB));
        msg.msg_name = (char *)at("127.255.255.255", 9);
        msg.msg_namelen = sizeof from;
        S(sendmsg, ACCES, "a broadcast address", sendmsg(s, &msg, 0));
        msg.msg_name = (char *)elsewhere();
        S(sendmsg, AFNOSUPPORT, "another family", sendmsg(s, &msg, 0));
        msg.msg_name = (char *)at("127.0.0.1", port);
        msg.msg_namelen = 2;
        S(sendmsg, INVAL, "an address of 2 bytes", sendmsg(s, &msg, 0));
        msg.msg_name = NOWHERE;
        msg.msg_namelen = sizeof from;
        S(sendmsg, FAULT, "no memory at the address", sendmsg(s, &msg, 0));
        msg.msg_iov = &all;
        msg.msg_name = (char *)at("127.0.0.1", port);
        S(sendmsg, MSGSIZE, "a datagram of 64 KB", sendmsg(s, &msg, 0));
    }
#endif
    soclose(s);
    soclose(to);
    soclose(peer);
}
