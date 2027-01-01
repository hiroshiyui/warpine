/* SPDX-License-Identifier: GPL-3.0-or-later */
/* streams.c - making, naming and connecting sockets, and streams' data. */
#include <stdio.h>
#include <string.h>
#include "socket_errors.h"

static void making(void)
{
#ifdef __x86_64__
    S(socket, AFNOSUPPORT, "no internet family", socket(1, SOCK_STREAM, 0));
#else
    S(socket, PFNOSUPPORT, "no internet family", socket(1, SOCK_STREAM, 0));
#endif
    S(socket, SOCKTNOSUPPORT, "a type that is none", socket(AF_INET, 9, 0));
    S(socket, PROTONOSUPPORT, "a stream of datagrams' protocol", socket(AF_INET, SOCK_STREAM, IPPROTO_UDP));
    S(socket, INVAL, "a protocol below 0", socket(AF_INET, SOCK_STREAM, -1));
}

static void naming(void)
{
    int s = socket(AF_INET, SOCK_STREAM, 0), l = listener(1), d = bound(SOCK_DGRAM), a, b;
    struct sockaddr_in name;
    LENGTH len = sizeof name;
    int one = 1;

    BAD(bind, bind(NO_SOCKET, AT("127.0.0.1", 0)));
    S(bind, FAULT, "no memory at the address", bind(s, NOWHERE, sizeof name));
    S(bind, INVAL, "an address of 2 bytes", bind(s, at("127.0.0.1", 0), 2));
    S(bind, INVAL, "an address already", bind(l, AT("127.0.0.1", 0)));
    S(bind, AFNOSUPPORT, "another family", bind(s, elsewhere(), sizeof name));
    S(bind, ADDRINUSE, "another socket's port", bind(s, AT("127.0.0.1", port_of(l))));
    S(bind, ADDRNOTAVAIL, "an address for documents", bind(s, AT("192.0.2.1", 0)));

    BAD(listen, listen(NO_SOCKET, 1));
    S(listen, OPNOTSUPP, "datagrams", listen(d, 1));
    /* Two sockets may share a port that neither listens at yet. */
    a = socket(AF_INET, SOCK_STREAM, 0);
    b = socket(AF_INET, SOCK_STREAM, 0);
    needs("SO_REUSEADDR", setsockopt(a, SOL_SOCKET, SO_REUSEADDR, (char *)&one, sizeof one) == 0);
    needs("SO_REUSEADDR", setsockopt(b, SOL_SOCKET, SO_REUSEADDR, (char *)&one, sizeof one) == 0);
    needs("bind", bind(a, AT("127.0.0.1", 0)) == 0);
    needs("bind", bind(b, AT("127.0.0.1", port_of(a))) == 0);
    needs("listen", listen(a, 1) == 0);
    S(listen, ADDRINUSE, "another socket listens there", listen(b, 1));
    soclose(a);
    soclose(b);

    BAD(getsockname, getsockname(NO_SOCKET, (struct sockaddr *)&name, &len));
    S(getsockname, FAULT, "no memory for the address", getsockname(l, NOWHERE, &len));
    S(getsockname, FAULT, "no memory for its length", getsockname(l, (struct sockaddr *)&name, NOWHERE));
    BAD(getpeername, getpeername(NO_SOCKET, (struct sockaddr *)&name, &len));
    S(getpeername, FAULT, "no memory for the address", getpeername(l, NOWHERE, &len));
    S(getpeername, NOTCONN, "a stream that listens", getpeername(l, (struct sockaddr *)&name, &len));

#ifdef __x86_64__
    BAD(close, close(NO_SOCKET));
#else
    BAD(soclose, soclose(NO_SOCKET));
#endif
    soclose(s);
    soclose(l);
    soclose(d);
}

static void connections(void)
{
    int pair[2], more[2], l = listener(1), s = socket(AF_INET, SOCK_STREAM, 0), d = socket(AF_INET, SOCK_DGRAM, 0);
    int gone = bound(SOCK_STREAM), full;
    LENGTH len = sizeof(struct sockaddr_in);

    BAD(connect, connect(NO_SOCKET, AT("127.0.0.1", 1)));
    S(connect, FAULT, "no memory at the address", connect(s, NOWHERE, sizeof(struct sockaddr_in)));
    S(connect, INVAL, "an address of 2 bytes", connect(s, at("127.0.0.1", 1), 2));
    S(connect, AFNOSUPPORT, "another family", connect(s, elsewhere(), sizeof(struct sockaddr_in)));
    S(connect, OPNOTSUPP, "a socket that listens", connect(l, AT("127.0.0.1", port_of(gone))));
    S(connect, CONNREFUSED, "a port nobody listens at", connect(s, AT("127.0.0.1", port_of(gone))));
    S(connect, ACCES, "a broadcast address", connect(d, AT("127.255.255.255", 9)));
    connected(pair);
    S(connect, ISCONN, "a connected socket", connect(pair[0], AT("127.0.0.1", port_of(l))));
    S(listen, INVAL, "a connected socket", listen(pair[0], 1));
    soclose(s);
    s = connecting(&full, more);
    S(connect, INPROGRESS, "a non-blocking socket", connect(s, AT("127.0.0.1", port_of(full))));
    S(connect, ALREADY, "the same once more", connect(s, AT("127.0.0.1", port_of(full))));
#ifndef __x86_64__
    blocking(s, 1);
    so_cancel(s);
    S(connect, INTR, "so_cancel", connect(s, AT("127.0.0.1", port_of(full))));
#endif
    soclose(s);
    soclose(full);
    soclose(more[0]);
    soclose(more[1]);

    BAD(accept, accept(NO_SOCKET, NULL, NULL));
    S(accept, FAULT, "no memory for the address", accept(l, NOWHERE, &len));
    S(accept, FAULT, "no memory for its length", accept(l, at("127.0.0.1", 0), NOWHERE));
    S(accept, INVAL, "a socket that does not listen", accept(gone, NULL, NULL));
    S(accept, OPNOTSUPP, "datagrams", accept(d, NULL, NULL));
    blocking(l, 0);
    S(accept, WOULDBLOCK, "nobody connects", accept(l, NULL, NULL));
#ifndef __x86_64__
    blocking(l, 1);
    so_cancel(l);
    S(accept, INTR, "so_cancel", accept(l, NULL, NULL));
#endif

    BAD(shutdown, shutdown(NO_SOCKET, 0));
    S(shutdown, INVAL, "how is 3", shutdown(pair[0], 3));
    S(shutdown, NOTCONN, "a socket of no connection", shutdown(gone, 2));
    soclose(pair[0]);
    soclose(pair[1]);
    soclose(l);
    soclose(d);
    soclose(gone);
}

static void data(void)
{
    static char buf[64];
    int pair[2], s = socket(AF_INET, SOCK_STREAM, 0);

    connected(pair);
    BAD(send, send(NO_SOCKET, buf, 1, 0));
    S(send, FAULT, "no memory at the data", send(pair[0], NOWHERE, 1, 0));
    S(send, NOTCONN, "a stream of no connection", send(s, buf, 1, 0));
    S(sendto, NOTCONN, "a stream of no connection", sendto(s, buf, 1, 0, NULL, 0));
    BAD(recv, recv(NO_SOCKET, buf, 1, 0));
    S(recv, FAULT, "no memory for the data", recv(pair[0], NOWHERE, 1, 0));
    S(recv, NOTCONN, "a stream of no connection", recv(s, buf, 1, 0));
    S(recvfrom, NOTCONN, "a stream of no connection", recvfrom(s, buf, 1, 0, NULL, NULL));
    S(recv, INVAL, "no urgent data", recv(pair[0], buf, 1, MSG_OOB));
    S(recvfrom, INVAL, "no urgent data", recvfrom(pair[0], buf, 1, MSG_OOB, NULL, NULL));
#ifndef __x86_64__
    so_cancel(pair[0]);
    S(recv, INTR, "so_cancel", recv(pair[0], buf, 1, 0));
    so_cancel(pair[0]);
    S(recvfrom, INTR, "so_cancel", recvfrom(pair[0], buf, 1, 0, NULL, NULL));
#endif
    S(recv, WOULDBLOCK, "MSG_DONTWAIT, and nothing came", recv(pair[0], buf, 1, MSG_DONTWAIT));
    blocking(pair[0], 0);
    S(recv, WOULDBLOCK, "a non-blocking socket", recv(pair[0], buf, 1, 0));
    S(recvfrom, WOULDBLOCK, "a non-blocking socket", recvfrom(pair[0], buf, 1, 0, NULL, NULL));
    fill(pair[0]);
    S(send, WOULDBLOCK, "a stream that is full", send(pair[0], buf, 1, 0));
    S(sendto, WOULDBLOCK, "a stream that is full", sendto(pair[0], buf, 1, 0, NULL, 0));
#ifndef __x86_64__
    blocking(pair[0], 1);
    so_cancel(pair[0]);
    S(send, INTR, "so_cancel", send(pair[0], buf, 1, 0));
    so_cancel(pair[0]);
    S(sendto, INTR, "so_cancel", sendto(pair[0], buf, 1, 0, NULL, 0));
#endif
    needs("shutdown", shutdown(pair[1], 1) == 0);
    S(send, PIPE, "a stream shut down", send(pair[1], buf, 1, 0));
    S(sendto, PIPE, "a stream shut down", sendto(pair[1], buf, 1, 0, NULL, 0));
    soclose(pair[0]);
    soclose(pair[1]);
    soclose(s);
}

#ifndef __x86_64__
/* Lists of buffers. */
static void lists(void)
{
    static char buf[64];
    static struct iovec many[1025];
    struct iovec one = { buf, 1 }, bad = { NOWHERE, 1 };
    struct msghdr msg;
    int pair[2], s = socket(AF_INET, SOCK_STREAM, 0);

    connected(pair);
    memset(&msg, 0, sizeof msg);
    msg.msg_iov = &one;
    msg.msg_iovlen = 1;

    BAD(writev, writev(NO_SOCKET, &one, 1));
    S(writev, FAULT, "no memory at the list", writev(pair[0], NOWHERE, 1));
    S(writev, FAULT, "no memory at a buffer", writev(pair[0], &bad, 1));
    S(writev, INVAL, "no buffer", writev(pair[0], &one, 0));
    S(writev, INVAL, "1025 buffers", writev(pair[0], many, 1025));
    S(writev, NOTCONN, "a stream of no connection", writev(s, &one, 1));
    BAD(readv, readv(NO_SOCKET, &one, 1));
    S(readv, FAULT, "no memory at the list", readv(pair[0], NOWHERE, 1));
    S(readv, FAULT, "no memory for a buffer", readv(pair[0], &bad, 1));
    S(readv, INVAL, "no buffer", readv(pair[0], &one, 0));
    S(readv, NOTCONN, "a stream of no connection", readv(s, &one, 1));
    BAD(sendmsg, sendmsg(NO_SOCKET, &msg, 0));
    S(sendmsg, FAULT, "no memory at the header", sendmsg(pair[0], NOWHERE, 0));
    S(sendmsg, NOTCONN, "a stream of no connection", sendmsg(s, &msg, 0));
    BAD(recvmsg, recvmsg(NO_SOCKET, &msg, 0));
    S(recvmsg, FAULT, "no memory for the header", recvmsg(pair[0], NOWHERE, 0));
    S(recvmsg, NOTCONN, "a stream of no connection", recvmsg(s, &msg, 0));
    S(recvmsg, INVAL, "no urgent data", recvmsg(pair[0], &msg, MSG_OOB));
    msg.msg_accrights = buf;
    msg.msg_accrightslen = 4;
    S(sendmsg, OPNOTSUPP, "access rights", sendmsg(pair[0], &msg, 0));
    msg.msg_accrightslen = 0;
    msg.msg_iovlen = 0;
    S(sendmsg, INVAL, "no buffer", sendmsg(pair[0], &msg, 0));
    S(recvmsg, INVAL, "no buffer", recvmsg(pair[0], &msg, 0));
    msg.msg_iovlen = 1;

    so_cancel(pair[0]);
    S(readv, INTR, "so_cancel", readv(pair[0], &one, 1));
    so_cancel(pair[0]);
    S(recvmsg, INTR, "so_cancel", recvmsg(pair[0], &msg, 0));
    blocking(pair[0], 0);
    S(readv, WOULDBLOCK, "a non-blocking socket", readv(pair[0], &one, 1));
    S(recvmsg, WOULDBLOCK, "a non-blocking socket", recvmsg(pair[0], &msg, 0));
    fill(pair[0]);
    S(writev, WOULDBLOCK, "a stream that is full", writev(pair[0], &one, 1));
    S(sendmsg, WOULDBLOCK, "a stream that is full", sendmsg(pair[0], &msg, 0));
    blocking(pair[0], 1);
    so_cancel(pair[0]);
    S(writev, INTR, "so_cancel", writev(pair[0], &one, 1));
    so_cancel(pair[0]);
    S(sendmsg, INTR, "so_cancel", sendmsg(pair[0], &msg, 0));
    shutdown(pair[1], 1);
    S(writev, PIPE, "a stream shut down", writev(pair[1], &one, 1));
    S(sendmsg, PIPE, "a stream shut down", sendmsg(pair[1], &msg, 0));
    soclose(pair[0]);
    soclose(pair[1]);
    soclose(s);
}

static void files_on_streams(void)
{
    static char buf[64];
    struct sf_parms parms;
    HFILE file, unread;
    ULONG action;
    int pair[2], number = NO_SOCKET, s = socket(AF_INET, SOCK_STREAM, 0);
    long none = -1, taken = s;
    int l = listener(1), d = bound(SOCK_DGRAM);

    memset(&parms, 0, sizeof parms);
    needs("a file", DosOpen((PSZ)"C:\\SOCKERR.TMP", &file, &action, 16, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR);
    needs("the file again", DosOpen((PSZ)"C:\\SOCKERR.TMP", &unread, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS,
                                    OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR);
    connected(pair);
    parms.file_handle = (int)file;
    parms.file_bytes = (size_t)-1;
    TBAD(send_file, send_file(&number, &parms, 0));
    T(send_file, FAULT, "no memory at the parameters", send_file(&pair[0], NOWHERE, 0));
    T(send_file, FAULT, "no memory at the socket's number", send_file(NOWHERE, &parms, 0));
    parms.header_data = NOWHERE;
    parms.header_length = 4;
    T(send_file, FAULT, "no memory at the header", send_file(&pair[0], &parms, 0));
    parms.header_length = 0;
    T(send_file, NOTCONN, "a stream of no connection", send_file(&s, &parms, 0));
    T(send_file, OPNOTSUPP, "a socket for datagrams", send_file(&d, &parms, 0));
    parms.file_offset = 17;
    T(send_file, INVAL, "an offset past the end", send_file(&pair[0], &parms, 0));
    parms.file_offset = 0;
    parms.file_handle = 9999;
    T(send_file, BADF, "no such file", send_file(&pair[0], &parms, 0));
    parms.file_handle = (int)unread;
    T(send_file, BADF, "a file opened to write", send_file(&pair[0], &parms, 0));
    parms.file_handle = (int)file;
    parms.file_offset = 0;
    parms.file_bytes = (size_t)-1;
    blocking(pair[0], 0);
    fill(pair[0]);
    T(send_file, WOULDBLOCK, "a stream that is full", send_file(&pair[0], &parms, 0));
    blocking(pair[0], 1);
    so_cancel(pair[0]);
    T(send_file, INTR, "so_cancel", send_file(&pair[0], &parms, 0));
    shutdown(pair[1], 1);
    T(send_file, PIPE, "a stream shut down", send_file(&pair[1], &parms, 0));
    DosClose(file);
    DosClose(unread);
    DosDelete((PSZ)"C:\\SOCKERR.TMP");

    TBAD(accept_and_recv, accept_and_recv(NO_SOCKET, &none, NULL, NULL, NULL, NULL, buf, sizeof buf));
    T(accept_and_recv, FAULT, "no memory for the new number", accept_and_recv(l, NOWHERE, NULL, NULL, NULL, NULL, buf, sizeof buf));
    T(accept_and_recv, FAULT, "no memory for the data", accept_and_recv(l, &none, NULL, NULL, NULL, NULL, NOWHERE, 64));
    T(accept_and_recv, OPNOTSUPP, "a socket to take it", accept_and_recv(l, &taken, NULL, NULL, NULL, NULL, buf, sizeof buf));
    T(accept_and_recv, OPNOTSUPP, "datagrams", accept_and_recv(d, &none, NULL, NULL, NULL, NULL, buf, sizeof buf));
    T(accept_and_recv, INVAL, "a socket that does not listen", accept_and_recv(pair[0], &none, NULL, NULL, NULL, NULL, buf, sizeof buf));
    so_cancel(l);
    T(accept_and_recv, INTR, "so_cancel", accept_and_recv(l, &none, NULL, NULL, NULL, NULL, buf, sizeof buf));
    blocking(l, 0);
    T(accept_and_recv, WOULDBLOCK, "nobody connects", accept_and_recv(l, &none, NULL, NULL, NULL, NULL, buf, sizeof buf));
    BAD(so_cancel, so_cancel(NO_SOCKET));

    T(socketpair, FAULT, "no memory for the numbers", socketpair(1, SOCK_STREAM, 0, NOWHERE));
    T(socketpair, OPNOTSUPP, "an internet family", socketpair(AF_INET, SOCK_STREAM, 0, pair));
    T(socketpair, AFNOSUPPORT, "no family", socketpair(99, SOCK_STREAM, 0, pair));
    T(socketpair, SOCKTNOSUPPORT, "raw", socketpair(1, SOCK_RAW, 0, pair));
    T(socketpair, PROTONOSUPPORT, "a protocol", socketpair(1, SOCK_STREAM, IPPROTO_TCP, pair));
    soclose(pair[0]);
    soclose(pair[1]);
    soclose(s);
    soclose(l);
    soclose(d);
}
#endif

void streams(void)
{
    making();
    naming();
    connections();
    data();
#ifndef __x86_64__
    lists();
    files_on_streams();
#endif
}
