/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * socket44_test.c - sockets from a program built with Open Watcom's own
 * OS/2 TCP/IP headers (h/os2/sys/socket.h, netinet/in.h): the later 32-bit
 * stack's BSD 4.4 structures, a `sin_len` byte before an 8-bit
 * `sin_family`. Warpine reads them as well as TCP/IP 4.0's BSD 4.3 ones,
 * and gives this program its addresses back in its own layout (ADR-0181).
 * AF_INET6 is 24, as the headers define it. IP_TTL and SO_RCVTIMEO (a
 * struct timeval of two longs) are the headers' numbers too.
 *
 * The calls come from SO32DLL by TCP/IP 4.0's ordinals (DosLoadModule /
 * DosQueryProcAddr, as socket_test does): Open Watcom's tcpip32.lib names
 * TCPIP32.DLL, a module Warpine does not serve.
 *
 * Build: make -C samples/socket44_test
 * Run:   cargo run -- samples/socket44_test/socket44_test.exe
 */

#define INCL_DOS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <sys/time.h>
#include <net/if.h>
#include <sys/sockio.h>
#include <nerrno.h>

/* 127.0.0.1 in network order (x86 is little-endian; the headers declare
 * no htonl). */
#define LOOPBACK 0x0100007FUL

typedef int (_System *PFN_socket)(int, int, int);
typedef int (_System *PFN_one)(int);
typedef int (_System *PFN_addr)(int, struct sockaddr *, int);
typedef int (_System *PFN_addrp)(int, struct sockaddr *, int *);
typedef int (_System *PFN_listen)(int, int);
typedef int (_System *PFN_io)(int, char *, int, int);
typedef int (_System *PFN_void)(void);
typedef int (_System *PFN_setopt)(int, int, int, const void *, int);
typedef int (_System *PFN_getopt)(int, int, int, void *, int *);
typedef int (_System *PFN_ioctl)(int, int, char *, int);

static int passed = 0, failed = 0;

static void check( const char *what, int ok )
{
    printf( "%s %s\n", ok ? "ok" : "FAIL", what );
    if( ok ) passed++; else failed++;
}

int main( void )
{
    HMODULE so;
    char fail[64];
    PFN_socket p_socket;
    PFN_one p_soclose;
    PFN_addr p_bind, p_connect;
    PFN_addrp p_getsockname, p_accept;
    PFN_listen p_listen;
    PFN_io p_send, p_recv;
    PFN_void p_sock_errno;
    PFN_setopt p_setsockopt;
    PFN_getopt p_getsockopt;
    PFN_ioctl p_ioctl;
    struct ifreq reqs[16];
    struct ifconf conf;
    int i, found = 0;
    struct timeval tv;
    int ttl, u;
    struct sockaddr_in sin, name, peer;
    int s, c, a, len, rc;
    char buf[8];

    if( DosLoadModule( fail, sizeof( fail ), "SO32DLL", &so ) != 0 ) {
        printf( "FAIL DosLoadModule(SO32DLL)\n" );
        return 1;
    }
    DosQueryProcAddr( so, 16, NULL, (PFN *)&p_socket );
    DosQueryProcAddr( so, 17, NULL, (PFN *)&p_soclose );
    DosQueryProcAddr( so, 2, NULL, (PFN *)&p_bind );
    DosQueryProcAddr( so, 3, NULL, (PFN *)&p_connect );
    DosQueryProcAddr( so, 6, NULL, (PFN *)&p_getsockname );
    DosQueryProcAddr( so, 1, NULL, (PFN *)&p_accept );
    DosQueryProcAddr( so, 9, NULL, (PFN *)&p_listen );
    DosQueryProcAddr( so, 13, NULL, (PFN *)&p_send );
    DosQueryProcAddr( so, 10, NULL, (PFN *)&p_recv );
    DosQueryProcAddr( so, 20, NULL, (PFN *)&p_sock_errno );
    DosQueryProcAddr( so, 15, NULL, (PFN *)&p_setsockopt );
    DosQueryProcAddr( so, 7, NULL, (PFN *)&p_getsockopt );
    DosQueryProcAddr( so, 8, NULL, (PFN *)&p_ioctl );

    check( "the headers' sockaddr_in is BSD 4.4's", sizeof( sin ) == 16
           && offsetof( struct sockaddr_in, sin_family ) == 1 );
    s = p_socket( AF_INET, SOCK_STREAM, 0 );
    check( "socket(AF_INET)", s >= 0 );

    memset( &sin, 0, sizeof( sin ) );
    sin.sin_len = sizeof( sin );
    sin.sin_family = AF_INET;
    sin.sin_addr.s_addr = LOOPBACK;
    check( "bind(127.0.0.1:0) with sin_len and an 8-bit family",
           p_bind( s, (struct sockaddr *)&sin, sizeof( sin ) ) == 0 );

    memset( &name, 0xEE, sizeof( name ) );
    len = sizeof( name );
    rc = p_getsockname( s, (struct sockaddr *)&name, &len );
    check( "getsockname gives BSD 4.4's layout back", rc == 0 && len == 16
           && name.sin_len == 16 && name.sin_family == AF_INET && name.sin_port != 0
           && name.sin_addr.s_addr == LOOPBACK );
    check( "listen", p_listen( s, 1 ) == 0 );

    c = p_socket( AF_INET, SOCK_STREAM, 0 );
    check( "connect to it", p_connect( c, (struct sockaddr *)&name, sizeof( name ) ) == 0 );
    memset( &peer, 0xEE, sizeof( peer ) );
    len = sizeof( peer );
    a = p_accept( s, (struct sockaddr *)&peer, &len );
    check( "accept gives the peer in BSD 4.4's layout", a >= 0 && len == 16
           && peer.sin_len == 16 && peer.sin_family == AF_INET
           && peer.sin_addr.s_addr == LOOPBACK );

    p_send( c, "BSD44", 5, 0 );
    memset( buf, 0, sizeof( buf ) );
    check( "data goes through", p_recv( a, buf, sizeof( buf ), 0 ) == 5 && memcmp( buf, "BSD44", 5 ) == 0 );

    sin.sin_family = AF_UNIX;
    rc = p_bind( c, (struct sockaddr *)&sin, sizeof( sin ) );
    check( "an AF_UNIX address is refused", rc == -1 && p_sock_errno() == SOCEAFNOSUPPORT );

    /* Options by the headers' numbers. */
    ttl = 33;
    rc = p_setsockopt( c, IPPROTO_IP, IP_TTL, &ttl, sizeof( ttl ) );
    ttl = 0;
    len = sizeof( ttl );
    check( "IP_TTL set and read back", rc == 0
           && p_getsockopt( c, IPPROTO_IP, IP_TTL, &ttl, &len ) == 0 && ttl == 33 );
    u = p_socket( AF_INET, SOCK_DGRAM, 0 );
    sin.sin_family = AF_INET;
    sin.sin_port = 0;
    p_bind( u, (struct sockaddr *)&sin, sizeof( sin ) );
    tv.tv_sec = 1;
    tv.tv_usec = 0;
    rc = p_setsockopt( u, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof( tv ) );
    memset( &tv, 0, sizeof( tv ) );
    len = sizeof( tv );
    check( "SO_RCVTIMEO set and read back as a timeval", rc == 0
           && p_getsockopt( u, SOL_SOCKET, SO_RCVTIMEO, &tv, &len ) == 0 && tv.tv_sec == 1 && len == 8 );
    rc = p_recv( u, buf, sizeof( buf ), 0 );
    check( "... a recv with nothing to read times out", rc == -1 && p_sock_errno() == SOCEWOULDBLOCK );
    p_soclose( u );

    /* The interface list, by sys/sockio.h's SIOCGIFCONF: the loopback's
     * ifreq, its sockaddr in this program's layout. */
    conf.ifc_len = sizeof( reqs );
    conf.ifc_buf = (caddr_t)reqs;
    rc = p_ioctl( c, SIOCGIFCONF, (char *)&conf, sizeof( conf ) );
    for( i = 0; rc == 0 && i < conf.ifc_len / (int)sizeof( struct ifreq ); i++ ) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)&reqs[i].ifr_addr;
        if( a->sin_len == 16 && a->sin_family == AF_INET && a->sin_addr.s_addr == LOOPBACK ) found = 1;
    }
    check( "SIOCGIFCONF lists the loopback in BSD 4.4's layout", found );

    /* AF_INET6 is 24 here; a host without IPv6 refuses it. */
    rc = p_socket( AF_INET6, SOCK_DGRAM, 0 );
    if( rc >= 0 ) {
        check( "socket(AF_INET6 = 24)", 1 );
        p_soclose( rc );
    } else {
        printf( "skipped socket(AF_INET6): error %d\n", p_sock_errno() );
    }

    p_soclose( a );
    p_soclose( c );
    p_soclose( s );
    printf( "socket44_test: %d passed, %d failed\n", passed, failed );
    return failed != 0;
}
