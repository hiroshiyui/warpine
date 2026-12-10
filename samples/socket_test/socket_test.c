/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * socket_test.c — OS/2 TCP/IP socket API smoke test for Warpine
 *
 * Tests SO32DLL.DLL and TCP32DLL.DLL via DosLoadModule / DosQueryProcAddr,
 * by TCP/IP 4.0's public ordinals (ADR-0173).
 * Exercises: sock_init, socket, setsockopt, getsockopt, bind, getsockname,
 *            listen, select, os2_select, connect, accept, send, recv,
 *            so_cancel (with and without a thread blocked in recv),
 *            addsockettolist / removesocketfromlist, soclose,
 *            gethostbyname, getservbyname, sock_errno.
 *
 * Build: make -C samples/socket_test
 * Run:   cargo run -- samples/socket_test/socket_test.exe
 *
 * Requires Warpine with SO32DLL builtin module support.
 * The test is self-contained — no real network required beyond loopback.
 */

#define INCL_DOS
#define INCL_VIO
#include <os2.h>
#include <string.h>
#include <stdio.h>

/* ── Minimal BSD socket type/constant definitions ──────────────────────────── */

typedef unsigned long  SOCKET;
typedef unsigned short u_short;
typedef unsigned long  u_long;

#define AF_INET        2
#define SOCK_STREAM    1
#define SOL_SOCKET     0xFFFF
#define SO_REUSEADDR   0x0004
#define SO_TYPE        0x1008
#define INADDR_LOOPBACK 0x7F000001UL  /* 127.0.0.1 in host byte order */

#pragma pack(1)

struct in_addr {
    u_long s_addr;
};

struct sockaddr_in {
    short          sin_family;
    u_short        sin_port;
    struct in_addr sin_addr;
    char           sin_zero[8];
};

struct timeval {
    long tv_sec;
    long tv_usec;
};

/* OS/2 TCP/IP fd_set, as Open Watcom's h/os2/types.h declares it: a count
   and the socket numbers themselves (not a bit mask), packed to 4 bytes. */
#define FD_SETSIZE 64
#pragma pack( push, 4 )
typedef struct {
    unsigned short fd_count;
    int            fd_array[FD_SETSIZE];
} fd_set;
#pragma pack( pop )

#define FD_ZERO(s)       ((s)->fd_count = 0)
#define FD_SET(h, s)     do { if( (s)->fd_count < FD_SETSIZE ) \
                                  (s)->fd_array[(s)->fd_count++] = (int)(h); } while( 0 )
/* <types.h> calls __TCPFDIsSet for FD_ISSET; this loop does the same. */
static int fd_isset( SOCKET h, const fd_set *s )
{
    unsigned i;
    for( i = 0; i < s->fd_count; i++ ) {
        if( s->fd_array[i] == (int)h ) return 1;
    }
    return 0;
}
#define FD_ISSET(h, s)   fd_isset( (h), (s) )

/* hostent / servent (simplified — only fields we read) */
struct hostent {
    char   *h_name;
    char  **h_aliases;
    int     h_addrtype;
    int     h_length;
    char  **h_addr_list;
};
#define h_addr h_addr_list[0]

struct servent {
    char   *s_name;
    char  **s_aliases;
    int     s_port;
    char   *s_proto;
};

#pragma pack()

/* ── Function pointer types ─────────────────────────────────────────────────── */
typedef int   (_System *PFN_sock_init)(void);
typedef int   (_System *PFN_sock_errno)(void);
typedef SOCKET(_System *PFN_socket)(int, int, int);
typedef int   (_System *PFN_soclose)(SOCKET);
typedef int   (_System *PFN_bind)(SOCKET, struct sockaddr_in *, int);
typedef int   (_System *PFN_listen)(SOCKET, int);
typedef SOCKET(_System *PFN_accept)(SOCKET, struct sockaddr_in *, int *);
typedef int   (_System *PFN_connect)(SOCKET, struct sockaddr_in *, int);
typedef int   (_System *PFN_send)(SOCKET, const char *, int, int);
typedef int   (_System *PFN_recv)(SOCKET, char *, int, int);
typedef int   (_System *PFN_select)(int, fd_set *, fd_set *, fd_set *, struct timeval *);
typedef int   (_System *PFN_os2_select)(int *, int, int, int, long);
/* bsdselect (32): BSD bit masks of nfds bits, in 32-bit words (ADR-0183). */
typedef int   (_System *PFN_bsdselect)(int, u_long *, u_long *, u_long *, struct timeval *);
typedef int   (_System *PFN_one)(SOCKET);

/* so_cancel's thread: blocked in recv on `blocked_sock` until cancelled. */
#define SOCEINTR 10004
static PFN_one  p_so_cancel_g;
static int (_System *p_recv_g)(SOCKET, char *, int, int);
static int (_System *p_errno_g)(void);
static SOCKET   blocked_sock;
static volatile int blocked_rc = 0, blocked_err = 0;
static void _System blocked_recv( ULONG arg )
{
    char buf[4];
    (void)arg;
    blocked_rc = p_recv_g( blocked_sock, buf, sizeof( buf ), 0 );
    blocked_err = p_errno_g();
}
typedef int   (_System *PFN_getsockname)(SOCKET, struct sockaddr_in *, int *);
typedef int   (_System *PFN_setsockopt)(SOCKET, int, int, const char *, int);
typedef int   (_System *PFN_getsockopt)(SOCKET, int, int, char *, int *);
typedef struct hostent *(_System *PFN_gethostbyname)(const char *);
typedef struct servent *(_System *PFN_getservbyname)(const char *, const char *);

/* ── Helper macros ──────────────────────────────────────────────────────────── */

static int g_pass = 0, g_fail = 0;

static void check(const char *name, int ok)
{
    if (ok) {
        printf("  PASS  %s\n", name);
        g_pass++;
    } else {
        printf("  FAIL  %s\n", name);
        g_fail++;
    }
}

static u_short htons(u_short v)
{
    return (u_short)((v >> 8) | (v << 8));
}
static u_short ntohs(u_short v) { return htons(v); }
static u_long htonl(u_long v)
{
    return ((v & 0xFF) << 24) | ((v & 0xFF00) << 8) |
           ((v >> 8) & 0xFF00) | ((v >> 24) & 0xFF);
}

/* ── Main ──────────────────────────────────────────────────────────────────── */

int main(void)
{
    HMODULE hSo, hTcp;
    char    szFail[64];
    APIRET  rc;

    /* Function pointers */
    PFN_sock_init    p_sock_init;
    PFN_sock_errno   p_sock_errno;
    PFN_socket       p_socket;
    PFN_soclose      p_soclose;
    PFN_bind         p_bind;
    PFN_listen       p_listen;
    PFN_accept       p_accept;
    PFN_connect      p_connect;
    PFN_send         p_send;
    PFN_recv         p_recv;
    PFN_select       p_select;
    PFN_os2_select   p_os2_select;
    PFN_bsdselect    p_bsdselect;
    PFN_one          p_so_cancel, p_addsock, p_removesock;
    PFN_getsockname  p_getsockname;
    PFN_setsockopt   p_setsockopt;
    PFN_getsockopt   p_getsockopt;
    PFN_gethostbyname p_gethostbyname;
    PFN_getservbyname p_getservbyname;

    printf("socket_test: OS/2 TCP/IP socket API test for Warpine\n");
    printf("=====================================================\n");

    /* 1. Load SO32DLL */
    rc = DosLoadModule(szFail, sizeof(szFail), "SO32DLL", &hSo);
    check("DosLoadModule(SO32DLL)", rc == 0);
    if (rc != 0) {
        printf("  Cannot load SO32DLL (rc=%lu, fail=%s) — aborting\n", rc, szFail);
        return 1;
    }

    rc = DosLoadModule(szFail, sizeof(szFail), "TCP32DLL", &hTcp);
    check("DosLoadModule(TCP32DLL)", rc == 0);
    if (rc != 0) {
        return 1;
    }

    /* 2. Resolve ordinals: TCP/IP 4.0's (bitwiseworks libc's import lists),
     * select at Warpine's own 100 (ADR-0173). */
#define RESOLVE(var, ord) \
    rc = DosQueryProcAddr(hSo, ord, NULL, (PFN *)&var); \
    check("DosQueryProcAddr(" #ord ")", rc == 0)

    RESOLVE(p_sock_init,     26);
    RESOLVE(p_sock_errno,    20);
    RESOLVE(p_socket,        16);
    RESOLVE(p_soclose,       17);
    RESOLVE(p_bind,           2);
    RESOLVE(p_listen,         9);
    RESOLVE(p_accept,         1);
    RESOLVE(p_connect,        3);
    RESOLVE(p_send,          13);
    RESOLVE(p_recv,          10);
    RESOLVE(p_select,       100);
    RESOLVE(p_os2_select,    12);
    RESOLVE(p_bsdselect,     32);
    RESOLVE(p_so_cancel,     18);
    RESOLVE(p_addsock,       27);
    RESOLVE(p_removesock,    28);
    RESOLVE(p_getsockname,    6);
    RESOLVE(p_setsockopt,    15);
    RESOLVE(p_getsockopt,     7);
#define RESOLVE_TCP(var, ord) \
    rc = DosQueryProcAddr(hTcp, ord, NULL, (PFN *)&var); \
    check("DosQueryProcAddr(TCP32DLL " #ord ")", rc == 0)
    RESOLVE_TCP(p_gethostbyname, 11);
    RESOLVE_TCP(p_getservbyname, 24);

    /* 2b. By IBM's capital export names, as the Apache Portable Runtime
     * finds them: SOCKET is socket, SELECT the OS/2-form select (os2_select,
     * 12), not the fd_set one. */
    {
        PFN pf;
        check("DosQueryProcAddr(\"SOCKET\") is socket",
              DosQueryProcAddr(hSo, 0, "SOCKET", &pf) == 0 && pf == (PFN)p_socket);
        check("DosQueryProcAddr(\"SELECT\") is the OS/2-form select",
              DosQueryProcAddr(hSo, 0, "SELECT", &pf) == 0 && pf == (PFN)p_os2_select);
    }

    /* 3. sock_init */
    check("sock_init()", p_sock_init() == 0);

    /* 4. Create listening socket */
    SOCKET srv = p_socket(AF_INET, SOCK_STREAM, 0);
    check("socket(AF_INET, SOCK_STREAM, 0)", srv != (SOCKET)-1);
    if (srv == (SOCKET)-1) {
        printf("  Cannot create socket (sock_errno=%d) — aborting\n", p_sock_errno());
        return 1;
    }

    /* 5. SO_REUSEADDR */
    {
        int one = 1;
        int ret = p_setsockopt(srv, SOL_SOCKET, SO_REUSEADDR, (const char *)&one, sizeof(one));
        check("setsockopt(SO_REUSEADDR)", ret == 0);
    }

    /* 6. getsockopt(SO_TYPE) */
    {
        int type = 0, len = (int)sizeof(type);
        int ret = p_getsockopt(srv, SOL_SOCKET, SO_TYPE, (char *)&type, &len);
        check("getsockopt(SO_TYPE)", ret == 0 && type == SOCK_STREAM);
    }

    /* 7. Bind to 127.0.0.1:0 */
    {
        struct sockaddr_in sa;
        memset(&sa, 0, sizeof(sa));
        sa.sin_family      = AF_INET;
        sa.sin_port        = htons(0);
        sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        int ret = p_bind(srv, &sa, sizeof(sa));
        check("bind(127.0.0.1:0)", ret == 0);
    }

    /* 8. getsockname — read assigned port */
    u_short assigned_port = 0;
    {
        struct sockaddr_in sa;
        int len = (int)sizeof(sa);
        int ret = p_getsockname(srv, &sa, &len);
        check("getsockname()", ret == 0);
        assigned_port = ntohs(sa.sin_port);
    }

    /* 9. Listen */
    check("listen(backlog=1)", p_listen(srv, 1) == 0);

    /* 10. Connect (second socket) */
    SOCKET cli = p_socket(AF_INET, SOCK_STREAM, 0);
    check("socket(client)", cli != (SOCKET)-1);
    {
        struct sockaddr_in sa;
        memset(&sa, 0, sizeof(sa));
        sa.sin_family      = AF_INET;
        sa.sin_port        = htons(assigned_port);
        sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        int ret = p_connect(cli, &sa, sizeof(sa));
        check("connect(loopback)", ret == 0);
    }

    /* 11. select() on listening socket — should be readable */
    {
        fd_set rfds;
        struct timeval tv;
        FD_ZERO(&rfds);
        FD_SET(srv, &rfds);
        tv.tv_sec  = 1;
        tv.tv_usec = 0;
        int nready = p_select((int)srv + 1, &rfds, 0, 0, &tv);
        check("select(srv readable)", nready > 0 && FD_ISSET(srv, &rfds));
        check("select(fd_count is the ready count)", rfds.fd_count == 1);
    }

    /* 11b. os2_select(): read list, then write list; the connected client
     * is writable, the listening socket readable; nothing is set to -1. */
    {
        int socks[2];
        socks[0] = (int)srv;
        socks[1] = (int)cli;
        int nready = p_os2_select(socks, 1, 1, 0, 1000L);
        check("os2_select(srv readable, cli writable)", nready == 2);
        check("os2_select(ready numbers kept)", socks[0] == (int)srv && socks[1] == (int)cli);

        /* Only the client to read: nothing arrives, the timeout passes and
         * the array is left as it was. */
        socks[0] = (int)cli;
        nready = p_os2_select(socks, 1, 0, 0, 0L);
        check("os2_select(timeout gives 0)", nready == 0 && socks[0] == (int)cli);

        /* The listening socket to read with the client to read too: the
         * client is not ready, so it becomes -1. */
        socks[0] = (int)cli;
        socks[1] = (int)srv;
        nready = p_os2_select(socks, 2, 0, 0, 1000L);
        check("os2_select(not ready set to -1)", nready == 1 && socks[0] == -1 && socks[1] == (int)srv);

        socks[0] = 0x1234;
        check("os2_select(no socket fails)", p_os2_select(socks, 1, 0, 0, 0L) == -1);
    }

    /* 12. Accept */
    SOCKET acc = p_accept(srv, 0, 0);
    check("accept()", acc != (SOCKET)-1);

    /* 13. Send / recv */
    {
        const char *msg = "hello";
        int sent = p_send(cli, msg, 5, 0);
        check("send(5 bytes)", sent == 5);

        char buf[8] = {0};
        int got = p_recv(acc, buf, sizeof(buf) - 1, 0);
        check("recv(5 bytes)", got == 5 && memcmp(buf, msg, 5) == 0);
    }

    /* 13b. so_cancel: with no thread waiting, the next waiting call on the
     * socket (a blocking recv with nothing to read) ends with SOCEINTR;
     * then a thread blocked in recv is woken the same way. */
    {
        char buf[4];
        TID  tid;
        check("so_cancel()", p_so_cancel(acc) == 0);
        check("... the next recv ends with SOCEINTR", p_recv(acc, buf, sizeof(buf), 0) == -1 && p_sock_errno() == SOCEINTR);
        p_so_cancel_g = p_so_cancel;
        p_recv_g = p_recv;
        p_errno_g = p_sock_errno;
        blocked_sock = acc;
        rc = DosCreateThread(&tid, blocked_recv, 0, 0, 65536);
        check("a thread blocked in recv", rc == 0);
        DosSleep(300);
        check("... so_cancel from another thread", p_so_cancel(acc) == 0);
        rc = DosWaitThread(&tid, DCWW_WAIT);
        check("... wakes it: -1 and SOCEINTR", rc == 0 && blocked_rc == -1 && blocked_err == SOCEINTR);
        check("so_cancel(no socket) fails", p_so_cancel(0x1234) == -1);
    }

    /* 13c. The process's socket list. */
    check("removesocketfromlist()", p_removesock(acc) == 1);
    check("... not twice", p_removesock(acc) == 0);
    check("addsockettolist()", p_addsock(acc) == 1);
    check("addsockettolist(no socket)", p_addsock(0x1234) == 0);

    /* 14. gethostbyname("localhost") */
    {
        struct hostent *he = p_gethostbyname("localhost");
        check("gethostbyname(localhost)", he != NULL && he->h_addrtype == AF_INET);
        if (he != NULL) {
            unsigned char *ip = (unsigned char *)he->h_addr;
            printf("    resolved: %u.%u.%u.%u\n", ip[0], ip[1], ip[2], ip[3]);
        }
    }

    /* 15. getservbyname("http", "tcp") */
    {
        struct servent *se = p_getservbyname("http", "tcp");
        check("getservbyname(http/tcp)", se != NULL && ntohs((u_short)se->s_port) == 80);
        if (se != NULL) {
            printf("    http port=%d\n", ntohs((u_short)se->s_port));
        }
    }

    /* 16. sock_errno() after bad close */
    {
        p_soclose(0xDEAD);  /* invalid handle */
        int err = p_sock_errno();
        check("sock_errno() after bad soclose", err != 0);
    }

    /* 16b. Socket numbers are small, the lowest free first, so a BSD bit
     * mask holds them; bsdselect (32) reads and writes such masks
     * (ADR-0183). */
    {
        SOCKET a = p_socket(AF_INET, SOCK_STREAM, 0);
        SOCKET b;
        u_long rmask[2];
        struct timeval tv;
        int n;
        check("socket numbers are small", srv < 64 && cli < 64 && acc < 64 && a < 64);
        p_soclose(a);
        b = p_socket(AF_INET, SOCK_STREAM, 0);
        check("a closed number is given again", b == a);
        p_send(cli, "x", 1, 0);
        rmask[0] = rmask[1] = 0;
        rmask[acc / 32] |= 1UL << (acc % 32);
        rmask[srv / 32] |= 1UL << (srv % 32);
        tv.tv_sec = 2;
        tv.tv_usec = 0;
        n = p_bsdselect(64, rmask, NULL, NULL, &tv);
        check("bsdselect: the socket with data is readable",
              n == 1 && (rmask[acc / 32] & (1UL << (acc % 32))) && !(rmask[srv / 32] & (1UL << (srv % 32))));
        {
            char c;
            p_recv(acc, &c, 1, 0);
        }
        p_soclose(b);
        rmask[0] = rmask[1] = 0;
        rmask[b / 32] |= 1UL << (b % 32);
        check("bsdselect: a closed socket's bit fails",
              p_bsdselect(64, rmask, NULL, NULL, &tv) == -1 && p_sock_errno() == 10038);
    }

    /* 17. Close all sockets */
    check("soclose(acc)", p_soclose(acc) == 0);
    check("soclose(cli)", p_soclose(cli) == 0);
    check("soclose(srv)", p_soclose(srv) == 0);

    /* 18. Free module */
    rc = DosFreeModule(hSo);
    check("DosFreeModule(SO32DLL)", rc == 0);
    check("DosFreeModule(TCP32DLL)", DosFreeModule(hTcp) == 0);

    /* Results */
    printf("\n%d passed, %d failed\n", g_pass, g_fail);
    return g_fail > 0 ? 1 : 0;
}
