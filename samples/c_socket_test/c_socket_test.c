/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * c_socket_test.c - the TCP/IP calls through the SDK's socket headers
 * (<types.h>, <sys/socket.h>, <netinet/in.h>, <arpa/inet.h>, <netdb.h>,
 * <sys/ioctl.h>, <sys/uio.h>, <resolv.h>, <nerrno.h>), built by GCC or
 * clang and linked by name (lx-link, os2api.def): the source-level
 * compatibility of ADR-0123. A TCP connection over loopback carries the
 * data. Prints "PASS  <name>" / "FAIL  <name>", then
 * "c_socket_test: done <passed>/<total>".
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <sys/ioctl.h>
#include <net/if.h>
#include <netinet/ip_icmp.h>
#include <sys/uio.h>
#include <resolv.h>
#include <nerrno.h>

/* An ICMP message is as it is on the wire in both program kinds (RFC 792:
 * three times of 32 bits; the longest member is an IPv4 header). */
_Static_assert(ICMP_TSLEN == 20 && sizeof(struct icmp) == 28, "struct icmp");

static int has_loopback(int s);

static int passed, total;

static void check(const char *name, int ok)
{
    total++;
    if (ok) passed++;
    printf("%s  %s\n", ok ? "PASS" : "FAIL", name);
}

static void utility_checks(void)
{
    struct in_addr a;
    struct protoent *p;
    u_char msg[64];
    char name[64];
    int n;

    a.s_addr = inet_addr("127.0.0.1");
    check("inet_addr", a.s_addr == htonl(INADDR_LOOPBACK));
    check("inet_ntoa", strcmp(inet_ntoa(a), "127.0.0.1") == 0);
    a = inet_makeaddr(10, 7);
    check("inet_makeaddr (a structure returned)", a.s_addr == htonl(0x0a000007UL));
    check("inet_netof / inet_lnaof", inet_netof(a) == 10 && inet_lnaof(a) == 7);
    check("htons / ntohs", htons(0x1234) == 0x3412 && ntohs(0x3412) == 0x1234);
    p = getprotobyname("udp");
    check("getprotobyname", p != NULL && p->p_proto == IPPROTO_UDP);
    n = dn_comp((u_char *)"warpine.example", msg, sizeof(msg), NULL, NULL);
    check("dn_comp / dn_expand", n > 0 && dn_expand(msg, msg + n, msg, (u_char *)name, sizeof(name)) == n
          && strcmp(name, "warpine.example") == 0);
}

/* TCPIP32's own calls (ADR-0182), by their plain names. */
static void tcpip32_checks(void)
{
    struct in_addr a;
    struct hostent *h;
    struct sf_parms part;
    fd_set set;
    u_char net[4], nsap[8];
    HFILE file = 0;
    ULONG action, done;
    char buf[32];
    int sv[2];

    check("inet_aton", inet_aton("127.0.0.1", &a) == 1 && a.s_addr == htonl(INADDR_LOOPBACK) && inet_aton("no", &a) == 0);
    check("inet_net_pton / inet_net_ntop / inet_neta", inet_net_pton(AF_INET, "10.1/16", net, sizeof(net)) == 16
          && inet_net_ntop(AF_INET, net, 16, buf, sizeof(buf)) == buf && strcmp(buf, "10.1/16") == 0
          && inet_neta(0x0a01UL, buf, sizeof(buf)) == buf && strcmp(buf, "10.1") == 0);
    check("inet_nsap_addr / inet_nsap_ntoa", inet_nsap_addr("0x47.0005.80ff", nsap, sizeof(nsap)) == 5
          && strcmp(inet_nsap_ntoa(5, nsap, buf), "0x47.0005.80FF") == 0);
    h = gethostbyname2("127.0.0.1", AF_INET);
    check("gethostbyname2", h != NULL && h->h_addrtype == AF_INET && gethostbyname2("127.0.0.1", 99) == NULL);
    check("h_errno, its place and its text", h_errno == NETDB_INTERNAL && *tcp_h_errno1() == NETDB_INTERNAL
          && strcmp(hstrerror(HOST_NOT_FOUND), "Unknown host") == 0);
    *tcp_h_errno1() = NETDB_SUCCESS;
    check("h_errno as the program set it", h_errno == NETDB_SUCCESS);
    herror("c_socket_test herror");
    check("sock_strerror", strcmp(sock_strerror(SOCECONNREFUSED), "Connection refused") == 0);
    check("socketpair", socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    FD_ZERO(&set);
    FD_SET(sv[0], &set);
    check("__TCPFDIsSet", __TCPFDIsSet(sv[0], &set) && !__TCPFDIsSet(sv[1], &set));
    memset(&part, 0, sizeof(part));
    part.header_data = "sent";
    part.header_length = 4;
    DosOpen("SENT.TMP", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    DosWrite(file, " whole", 6, &done);
    part.file_handle = (int)file;
    part.file_bytes = (size_t)-1;
    check("send_file: a header and a file", send_file(&sv[0], &part, MSG_CLOSE) == 0 && sv[0] == -1 && part.bytes_sent == 10
          && recv(sv[1], buf, sizeof(buf), MSG_WAITALL) == 10 && memcmp(buf, "sent whole", 10) == 0);
    DosClose(file);
    DosDelete("SENT.TMP");
    check("os2_ioctl SIOSTATAT", os2_ioctl(sv[1], SIOSTATAT, buf, sizeof(buf)) == 0 && *(short *)buf > 0);
    soclose(sv[1]);
}

static void socket_checks(void)
{
    struct sockaddr_in peer, local;
    struct in_addr any;
    long accepted = -1, peer_len = sizeof(peer), local_len = sizeof(local);
    struct sockaddr_in sa;
    struct timeval tv;
    struct iovec iov[2];
    fd_set rd;
    char a[8], b[8], buf[16];
    int srv, cli, conn, len = sizeof(sa), on = 1, waiting = 0;
    int socks[2];

    check("sock_init", sock_init() == 0);
    srv = socket(PF_INET, SOCK_STREAM, 0);
    cli = socket(PF_INET, SOCK_STREAM, 0);
    check("socket", srv >= 0 && cli >= 0);
    check("setsockopt SO_REUSEADDR", setsockopt(srv, SOL_SOCKET, SO_REUSEADDR, (char *)&on, sizeof(on)) == 0);
    memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET;
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    check("bind / getsockname / listen", bind(srv, (struct sockaddr *)&sa, sizeof(sa)) == 0
          && getsockname(srv, (struct sockaddr *)&sa, &len) == 0 && sa.sin_port != 0 && listen(srv, SOMAXCONN) == 0);
    check("connect", connect(cli, (struct sockaddr *)&sa, sizeof(sa)) == 0);
    /* A call only TCPIP32 has does not change what this program's
     * addresses look like (BSD 4.3's 16-bit family). */
    inet_aton("10.0.0.1", &any);
    len = sizeof(peer);
    conn = accept(srv, (struct sockaddr *)&peer, &len);
    check("accept, the peer in this program's layout", conn >= 0 && peer.sin_family == AF_INET
          && peer.sin_addr.s_addr == htonl(INADDR_LOOPBACK));

    iov[0].iov_base = "hello "; iov[0].iov_len = 6;
    iov[1].iov_base = "world";  iov[1].iov_len = 5;
    check("writev, which moves its list", writev(cli, iov, 2) == 11 && iov[0].iov_len == 0 && iov[1].iov_len == 0);
    FD_ZERO(&rd);
    FD_SET(conn, &rd);
    tv.tv_sec = 2; tv.tv_usec = 0;
    check("select sees the data", select(0, &rd, NULL, NULL, &tv) == 1 && FD_ISSET(conn, &rd));
    socks[0] = cli; socks[1] = conn;
    check("os2_select: the data to read, not the other end", os2_select(socks, 2, 0, 0, 2000L) == 1
          && socks[0] == -1 && socks[1] == conn);
    DosSleep(50);
    check("ioctl FIONREAD", ioctl(conn, FIONREAD, (char *)&waiting, sizeof(waiting)) == 0 && waiting == 11);
    memset(a, 0, sizeof(a)); memset(b, 0, sizeof(b));
    iov[0].iov_base = a; iov[0].iov_len = 4;
    iov[1].iov_base = b; iov[1].iov_len = 7;
    check("readv", readv(conn, iov, 2) == 11 && memcmp(a, "hell", 4) == 0 && memcmp(b, "o world", 7) == 0
          && iov[0].iov_base == a + 4 && iov[0].iov_len == 0 && iov[1].iov_base == b + 7 && iov[1].iov_len == 0);
    check("send / recv", send(conn, "pong", 4, 0) == 4 && recv(cli, buf, sizeof(buf), 0) == 4 && memcmp(buf, "pong", 4) == 0);
    check("ioctl FIONBIO", ioctl(cli, FIONBIO, (char *)&on, sizeof(on)) == 0);
    check("ioctl SIOCGIFCONF lists the loopback, SIOCGIFFLAGS and SIOCGIFMTU", has_loopback(cli));
    check("a non-blocking recv: SOCEWOULDBLOCK", recv(cli, buf, sizeof(buf), 0) == -1 && sock_errno() == SOCEWOULDBLOCK);
    check("soclose", soclose(conn) == 0 && soclose(cli) == 0);
    cli = socket(PF_INET, SOCK_STREAM, 0);
    connect(cli, (struct sockaddr *)&sa, sizeof(sa));
    send(cli, "first", 5, 0);
    check("accept_and_recv", accept_and_recv(srv, &accepted, (struct sockaddr *)&peer, &peer_len, (struct sockaddr *)&local,
                                             &local_len, buf, sizeof(buf)) == 5
          && memcmp(buf, "first", 5) == 0 && peer.sin_family == AF_INET && local.sin_port == sa.sin_port
          && soclose(accepted) == 0 && soclose(cli) == 0 && soclose(srv) == 0);
    check("a closed socket: SOCENOTSOCK", soclose(srv) == -1
          && sock_errno() == SOCENOTSOCK);
}

/* The interface list (<net/if.h>, ADR-0181): an ifreq for 127.0.0.1,
 * SIOCGIFFLAGS by its name says IFF_LOOPBACK, SIOCGIFMTU gives its MTU. */
static int has_loopback(int s)
{
    struct ifreq reqs[32], one;
    struct ifconf conf;
    int i, n;
    conf.ifc_len = sizeof(reqs);
    conf.ifc_buf = (char *)reqs;
    if (ioctl(s, SIOCGIFCONF, (char *)&conf, sizeof(conf)) != 0) return 0;
    n = conf.ifc_len / (int)sizeof(struct ifreq);
    for (i = 0; i < n; i++) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)&reqs[i].ifr_addr;
        if (a->sin_family == AF_INET && a->sin_addr.s_addr == htonl(INADDR_LOOPBACK)) {
            one = reqs[i];
            if (ioctl(s, SIOCGIFFLAGS, (char *)&one, sizeof(one)) != 0 || !(one.ifr_flags & IFF_LOOPBACK)) return 0;
            /* Its MTU (SIOCGIFMTU, Warpine's own number). */
            one = reqs[i];
            return ioctl(s, SIOCGIFMTU, (char *)&one, sizeof(one)) == 0 && one.ifr_mtu >= 576;
        }
    }
    return 0;
}

int main(void)
{
    utility_checks();
    tcpip32_checks();
    socket_checks();
    printf("c_socket_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
