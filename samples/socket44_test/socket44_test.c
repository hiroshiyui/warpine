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
 * It links with Open Watcom's tcpip32.lib, as its programs do, so its
 * calls name TCPIP32.DLL, TCP/IP 4.21's module (ADR-0182), served by the
 * same code as SO32DLL. select takes the headers' count-and-array fd_set,
 * and FD_ISSET calls __TCPFDIsSet. TCP/IP 4.21's own calls (ADR-0182 step
 * 3): socketpair, accept_and_recv, send_file (a header, a file opened with
 * DosOpen, a trailer), os2_ioctl's SIOSTATAT, SIOSTATIF / SIOSTATIF42,
 * SIOSTATRT and SIOSTATARP (SIOSTATSO refused), inet_net_* of AF_INET6, sock_strerror, herror /
 * hstrerror, gethostbyname2 and BIND 4.9's inet_net_* / inet_neta /
 * inet_nsap_* routines.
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
#include <net/route.h>
#include <netinet/if_ether.h>
#include <sys/sockio.h>
#include <sys/ioctl.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <tcpustd.h>
#include <nerrno.h>

/* 127.0.0.1 in network order (x86 is little-endian; the headers declare
 * no htonl). */
#define LOOPBACK 0x0100007FUL

static int passed = 0, failed = 0;

static void check( const char *what, int ok )
{
    printf( "%s %s\n", ok ? "ok" : "FAIL", what );
    if( ok ) passed++; else failed++;
}

/* Read exactly len bytes from socket s (a stream may come in parts). */
static int recv_all( int s, char *buf, int len )
{
    int got = 0, n;
    while( got < len && ( n = recv( s, buf + got, len - got, 0 ) ) > 0 ) got += n;
    return got;
}

/* TCP/IP 4.21's own calls, on the listening socket s at address name. */
static void tables_checks( int s );

/* A thread's place for h_errno, and what it finds there. */
static int *its_place[2];
static int its_error[2];

static void APIENTRY its_h_errno( ULONG n )
{
    its_place[n] = &h_errno;
    its_error[n] = h_errno;
}

static void step_three( int s, struct sockaddr_in *name )
{
    int *place;
    int sv[2], c, rc, i, found = 0;
    long acc = -1, clen, llen;
    struct sockaddr_in cli, loc;
    char buf[64], text[32];
    unsigned char net[4], nsap[8], net6[16];
    char text6[48];
    struct sf_parms sfp;
    struct hostent *h;
    HFILE hf;
    ULONG action, written;
    short count;

    check( "socketpair(AF_UNIX) gives two connected sockets",
           socketpair( AF_UNIX, SOCK_STREAM, 0, sv ) == 0 && send( sv[0], "pair", 4, 0 ) == 4
           && recv_all( sv[1], buf, 4 ) == 4 && memcmp( buf, "pair", 4 ) == 0 );
    soclose( sv[0] );
    soclose( sv[1] );
    check( "socketpair(AF_INET) is refused",
           socketpair( AF_INET, SOCK_STREAM, 0, sv ) == -1 && sock_errno() == SOCEOPNOTSUPP );

    /* accept_and_recv: the connection and its first block at once. */
    c = socket( AF_INET, SOCK_STREAM, 0 );
    connect( c, (struct sockaddr *)name, sizeof( *name ) );
    send( c, "FIRST", 5, 0 );
    clen = llen = sizeof( cli );
    memset( buf, 0, sizeof( buf ) );
    rc = accept_and_recv( s, &acc, (struct sockaddr *)&cli, &clen, (struct sockaddr *)&loc, &llen, buf, sizeof( buf ) );
    check( "accept_and_recv accepts and gives the first block", rc == 5 && memcmp( buf, "FIRST", 5 ) == 0 && acc >= 0
           && cli.sin_addr.s_addr == LOOPBACK && loc.sin_port == name->sin_port );

    /* send_file: a header, the middle of a file, a trailer. */
    rc = DosOpen( "SENDFILE.TMP", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                  OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL );
    DosWrite( hf, "xxFILEDATAyy", 12, &written );
    memset( &sfp, 0, sizeof( sfp ) );
    sfp.header_data = "HDR:";
    sfp.header_length = 4;
    sfp.file_handle = (int)hf;
    sfp.file_offset = 2;
    sfp.file_bytes = 8;
    sfp.trailer_data = ":TRL";
    sfp.trailer_length = 4;
    memset( buf, 0, sizeof( buf ) );
    rc = send_file( &c, &sfp, 0 );
    check( "send_file sends the header, the file's part and the trailer", rc == 0 && sfp.bytes_sent == 16
           && sfp.file_size == 12 && recv_all( (int)acc, buf, 16 ) == 16 && memcmp( buf, "HDR:FILEDATA:TRL", 16 ) == 0 );
    sfp.header_length = sfp.trailer_length = 0;
    sfp.file_offset = 10;
    sfp.file_bytes = 8;
    check( "send_file past the file's end is SOCEINVAL", send_file( &c, &sfp, 0 ) == -1 && sock_errno() == SOCEINVAL );
    sfp.file_offset = 10;
    sfp.file_bytes = (size_t)-1;
    rc = send_file( &c, &sfp, MSG_CLOSE );
    check( "send_file to the file's end with MSG_CLOSE closes the socket", rc == 0 && c == -1
           && recv_all( (int)acc, buf, 3 ) == 2 && memcmp( buf, "yy", 2 ) == 0 );
    DosClose( hf );
    DosDelete( "SENDFILE.TMP" );
    soclose( (int)acc );

    /* os2_ioctl's SIOSTATAT: a count, then packed statatreq records. */
    rc = os2_ioctl( s, SIOSTATAT, buf, sizeof( buf ) );
    memcpy( &count, buf, 2 );
    for( i = 0; rc == 0 && i < count && 2 + ( i + 1 ) * 14 <= (int)sizeof( buf ); i++ ) {
        unsigned long a;
        memcpy( &a, buf + 2 + i * 14, 4 );
        if( a == LOOPBACK ) found = 1;
    }
    check( "os2_ioctl(SIOSTATAT) lists the loopback's address", found );
    tables_checks( s );

    check( "sock_strerror", strcmp( sock_strerror( SOCECONNREFUSED ), "Connection refused" ) == 0 );
    check( "hstrerror", strcmp( hstrerror( HOST_NOT_FOUND ), "Unknown host" ) == 0 );
    herror( "socket44_test herror" );
    h = gethostbyname2( "127.0.0.1", AF_INET );
    check( "gethostbyname2(AF_INET)", h != NULL && h->h_addrtype == AF_INET && h->h_length == 4
           && *(unsigned long *)h->h_addr_list[0] == LOOPBACK );
    check( "gethostbyname2 of another family is NULL", gethostbyname2( "127.0.0.1", 99 ) == NULL );
    /* The headers' h_errno is (*tcp_h_errno1()): a place, not the number. */
    check( "h_errno says why", h_errno == NETDB_INTERNAL );
    h_errno = NETDB_SUCCESS;
    check( "h_errno keeps what the program sets", h_errno == NETDB_SUCCESS );
    place = &h_errno;
    gethostbyname2( "127.0.0.1", 99 );
    check( "a kept address of h_errno has the next error", *place == NETDB_INTERNAL );
    /* Each thread has its own, and the next one has an ended thread's. */
    for( i = 0; i < 2; i++ ) {
        TID tid = 0;
        DosCreateThread( &tid, its_h_errno, (ULONG)i, 0, 32768 );
        DosWaitThread( &tid, DCWW_WAIT );
    }
    check( "h_errno is a thread's own", its_error[0] == NETDB_SUCCESS && its_error[1] == NETDB_SUCCESS
           && its_place[0] != NULL && its_place[0] != place && *place == NETDB_INTERNAL );
    check( "an ended thread's h_errno is the next one's", its_place[1] == its_place[0] );

    check( "inet_net_pton and inet_net_ntop", inet_net_pton( AF_INET, "10.1.2/23", net, sizeof( net ) ) == 23
           && net[0] == 10 && net[2] == 2 && inet_net_ntop( AF_INET, net, 23, text, sizeof( text ) ) == text
           && strcmp( text, "10.1.2/23" ) == 0 );
    check( "inet_net_pton and inet_net_ntop of AF_INET6", inet_net_pton( AF_INET6, "2001:db8::/32", net6, sizeof( net6 ) ) == 32
           && net6[1] == 0x01 && net6[3] == 0xb8 && inet_net_ntop( AF_INET6, net6, 32, text6, sizeof( text6 ) ) == text6
           && strcmp( text6, "2001:db8::/32" ) == 0 );
    check( "inet_neta", inet_neta( 0x0A01UL, text, sizeof( text ) ) == text && strcmp( text, "10.1" ) == 0 );
    check( "inet_nsap_addr and inet_nsap_ntoa", inet_nsap_addr( "0x47.0005.80ff", nsap, sizeof( nsap ) ) == 5
           && strcmp( inet_nsap_ntoa( 5, nsap, NULL ), "0x47.0005.80FF" ) == 0 );
}

/* os2_ioctl's other tables (round eight C6), in Open Watcom's packed
 * layouts: the interfaces' statistics, the routing table, the ARP table. */
static struct ifmib mib;
static struct rtentries routes;
static struct oarptab arp[4];

static void tables_checks( int s )
{
    int i, found = 0, good = 1;
    check( "the tables' records have Open Watcom's sizes", sizeof( struct iftable ) == 111
           && sizeof( struct ortentry ) == 64 && sizeof( struct oarptab ) == 40 );
    memset( &mib, 0xEE, sizeof( mib ) );
    if( os2_ioctl( s, SIOSTATIF42, (caddr_t)&mib, sizeof( mib ) ) == 0 ) {
        for( i = 0; i < mib.ifNumber && i < IFMIB_ENTRIES; i++ ) {
            if( strcmp( mib.iftable[i].iftDescr, "lo" ) == 0 && mib.iftable[i].iftType == 24 ) found = 1;
        }
    }
    check( "os2_ioctl(SIOSTATIF42) lists the loopback's statistics", found );
    memset( &mib, 0xEE, sizeof( mib ) );
    check( "os2_ioctl(SIOSTATIF) fills only the room given", os2_ioctl( s, SIOSTATIF, (caddr_t)&mib, 2 + 111 ) == 0
           && mib.ifNumber <= 1 && ((unsigned char *)&mib)[2 + 111] == 0xEE );
    memset( &routes, 0, sizeof( routes ) );
    if( os2_ioctl( s, SIOSTATRT, (caddr_t)&routes, sizeof( routes ) ) != 0 ) good = 0;
    for( i = 0; good && i < routes.hostcount + routes.netcount; i++ ) {
        if( i >= RTENTRY_COUNT || routes.rttable[i].rt_dst.sa_family != AF_INET
            || routes.rttable[i].rt_gateway.sa_len != 16 ) good = 0;
    }
    check( "os2_ioctl(SIOSTATRT) gives IPv4 routes in BSD 4.4's layout", good );
    check( "os2_ioctl(SIOSTATARP) takes room for one entry", os2_ioctl( s, SIOSTATARP, (caddr_t)arp, 40 ) == 0 );
    check( "os2_ioctl(SIOSTATARP) without room for an entry is SOCEINVAL",
           os2_ioctl( s, SIOSTATARP, (caddr_t)arp, 39 ) == -1 && sock_errno() == SOCEINVAL );
    check( "os2_ioctl(SIOSTATSO) is not served", os2_ioctl( s, SIOSTATSO, (caddr_t)arp, sizeof( arp ) ) == -1
           && sock_errno() == SOCEINVAL );
}

int main( void )
{
    fd_set rset;
    struct timeval wait;
    struct in_addr ia;
    struct ifreq reqs[16];
    struct ifconf conf;
    int i, found = 0;
    struct timeval tv;
    int ttl, u;
    struct sockaddr_in sin, name, peer;
    int s, c, a, len, rc;
    char buf[8];

    check( "the headers' sockaddr_in is BSD 4.4's", sizeof( sin ) == 16
           && offsetof( struct sockaddr_in, sin_family ) == 1 );
    s = socket( AF_INET, SOCK_STREAM, 0 );
    check( "socket(AF_INET)", s >= 0 );

    memset( &sin, 0, sizeof( sin ) );
    sin.sin_len = sizeof( sin );
    sin.sin_family = AF_INET;
    sin.sin_addr.s_addr = LOOPBACK;
    check( "bind(127.0.0.1:0) with sin_len and an 8-bit family",
           bind( s, (struct sockaddr *)&sin, sizeof( sin ) ) == 0 );

    memset( &name, 0xEE, sizeof( name ) );
    len = sizeof( name );
    rc = getsockname( s, (struct sockaddr *)&name, &len );
    check( "getsockname gives BSD 4.4's layout back", rc == 0 && len == 16
           && name.sin_len == 16 && name.sin_family == AF_INET && name.sin_port != 0
           && name.sin_addr.s_addr == LOOPBACK );
    check( "listen", listen( s, 1 ) == 0 );

    c = socket( AF_INET, SOCK_STREAM, 0 );
    check( "connect to it", connect( c, (struct sockaddr *)&name, sizeof( name ) ) == 0 );
    memset( &peer, 0xEE, sizeof( peer ) );
    len = sizeof( peer );
    a = accept( s, (struct sockaddr *)&peer, &len );
    check( "accept gives the peer in BSD 4.4's layout", a >= 0 && len == 16
           && peer.sin_len == 16 && peer.sin_family == AF_INET
           && peer.sin_addr.s_addr == LOOPBACK );

    send( c, "BSD44", 5, 0 );
    /* select on the headers' fd_set: a count and the socket numbers. */
    FD_ZERO( &rset );
    FD_SET( a, &rset );
    FD_SET( s, &rset );
    wait.tv_sec = 5;
    wait.tv_usec = 0;
    rc = select( a + 1, &rset, NULL, NULL, &wait );
    check( "select finds the accepted socket readable", rc == 1 && FD_ISSET( a, &rset ) && !FD_ISSET( s, &rset ) );
    memset( buf, 0, sizeof( buf ) );
    check( "data goes through", recv( a, buf, sizeof( buf ), 0 ) == 5 && memcmp( buf, "BSD44", 5 ) == 0 );

    check( "inet_aton", inet_aton( "127.0.0.1", &ia ) == 1 && ia.s_addr == LOOPBACK
           && inet_aton( "no.such", &ia ) == 0 );

    sin.sin_family = AF_UNIX;
    rc = bind( c, (struct sockaddr *)&sin, sizeof( sin ) );
    check( "an AF_UNIX address is refused", rc == -1 && sock_errno() == SOCEAFNOSUPPORT );

    /* Options by the headers' numbers. */
    ttl = 33;
    rc = setsockopt( c, IPPROTO_IP, IP_TTL, &ttl, sizeof( ttl ) );
    ttl = 0;
    len = sizeof( ttl );
    check( "IP_TTL set and read back", rc == 0
           && getsockopt( c, IPPROTO_IP, IP_TTL, &ttl, &len ) == 0 && ttl == 33 );
    u = socket( AF_INET, SOCK_DGRAM, 0 );
    sin.sin_family = AF_INET;
    sin.sin_port = 0;
    bind( u, (struct sockaddr *)&sin, sizeof( sin ) );
    tv.tv_sec = 1;
    tv.tv_usec = 0;
    rc = setsockopt( u, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof( tv ) );
    memset( &tv, 0, sizeof( tv ) );
    len = sizeof( tv );
    check( "SO_RCVTIMEO set and read back as a timeval", rc == 0
           && getsockopt( u, SOL_SOCKET, SO_RCVTIMEO, &tv, &len ) == 0 && tv.tv_sec == 1 && len == 8 );
    rc = recv( u, buf, sizeof( buf ), 0 );
    check( "... a recv with nothing to read times out", rc == -1 && sock_errno() == SOCEWOULDBLOCK );
    soclose( u );

    /* The interface list, by sys/sockio.h's SIOCGIFCONF: the loopback's
     * ifreq, its sockaddr in this program's layout. */
    conf.ifc_len = sizeof( reqs );
    conf.ifc_buf = (caddr_t)reqs;
    rc = ioctl( c, SIOCGIFCONF, (char *)&conf );
    for( i = 0; rc == 0 && i < conf.ifc_len / (int)sizeof( struct ifreq ); i++ ) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)&reqs[i].ifr_addr;
        if( a->sin_len == 16 && a->sin_family == AF_INET && a->sin_addr.s_addr == LOOPBACK ) found = 1;
    }
    check( "SIOCGIFCONF lists the loopback in BSD 4.4's layout", found );

    /* AF_INET6 is 24 here; a host without IPv6 refuses it. */
    rc = socket( AF_INET6, SOCK_DGRAM, 0 );
    if( rc >= 0 ) {
        check( "socket(AF_INET6 = 24)", 1 );
        soclose( rc );
    } else {
        printf( "skipped socket(AF_INET6): error %d\n", sock_errno() );
    }

    step_three( s, &name );

    soclose( a );
    soclose( c );
    soclose( s );
    printf( "socket44_test: %d passed, %d failed\n", passed, failed );
    return failed != 0;
}
