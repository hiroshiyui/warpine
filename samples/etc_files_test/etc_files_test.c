/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * etc_files_test.c - TCP/IP's database files in %ETC% (OS/2 TCP/IP keeps
 * HOSTS, NETWORKS and SERVICES in the directory the ETC variable names).
 *
 * The integration test writes C:\MPTN\ETC\HOSTS, NETWORKS, SERVICES and PROTOCOL
 * with names no host knows, and CONFIG.SYS's SET ETC=C:\MPTN\ETC. Then:
 * gethostbyname finds a name and an alias there, in any case, with
 * every address of the name's entries and their other names as aliases
 * (ADR-0181); gethostbyaddr names its address with its aliases;
 * gethostent walks that file;
 * getnetbyname and getnetent read NETWORKS; getservbyname (by name or
 * alias, with and without a protocol), getservbyport and getservent read
 * SERVICES; getprotobyname (by name or alias), getprotobynumber and
 * getprotoent read PROTOCOL; a name in none of them still reaches the host's resolver
 * (localhost). Every call is found by name (DosQueryProcAddr), as
 * TCP32DLL's ordinals are Warpine's own (ADR-0123).
 *
 * Prints "PASS  <name>" / "FAIL  <name>", then
 * "etc_files_test: <p> passed, <f> failed".
 */

#define INCL_DOS
#include <os2.h>
#include <string.h>
#include <stdio.h>

typedef unsigned long u_long;

/* <netdb.h>'s records. */
struct hostent {
    char  *h_name;
    char **h_aliases;
    int    h_addrtype;
    int    h_length;
    char **h_addr_list;
};
struct netent {
    char  *n_name;
    char **n_aliases;
    int    n_addrtype;
    u_long n_net;
};
struct protoent {
    char  *p_name;
    char **p_aliases;
    int    p_proto;
};
struct servent {
    char  *s_name;
    char **s_aliases;
    int    s_port;
    char  *s_proto;
};

#define AF_INET 2

typedef struct hostent *(_System *PFN_HNAME)(const char *);
typedef struct hostent *(_System *PFN_HADDR)(const char *, int, int);
typedef struct hostent *(_System *PFN_HENT)(void);
typedef struct netent  *(_System *PFN_NNAME)(const char *);
typedef struct netent  *(_System *PFN_NENT)(void);
typedef struct servent *(_System *PFN_SNAME)(const char *, const char *);
typedef struct servent *(_System *PFN_SPORT)(int, const char *);
typedef struct servent *(_System *PFN_SENT)(void);
typedef void (_System *PFN_SET)(int);
typedef unsigned short (_System *PFN_HTONS)(unsigned short);
typedef struct protoent *(_System *PFN_PNAME)(const char *);
typedef struct protoent *(_System *PFN_PNUM)(int);
typedef struct protoent *(_System *PFN_PENT)(void);

static int passed, failed;
static HMODULE tcp;

static void check(const char *name, int ok)
{
    printf("%s  %s\n", ok ? "PASS" : "FAIL", name);
    if (ok) passed++; else failed++;
}

static PFN find(const char *name)
{
    PFN p = NULL;
    if (DosQueryProcAddr(tcp, 0, (PSZ)name, &p) != 0) {
        printf("FAIL  %s not found\n", name);
        failed++;
    }
    return p;
}

/* Whether `h` is the hosts file's entry for 192.0.2.7 (TEST-NET-1). */
static int is_testbox(const struct hostent *h)
{
    const unsigned char *a;
    if (h == NULL || h->h_addr_list == NULL || h->h_addr_list[0] == NULL) return 0;
    a = (const unsigned char *)h->h_addr_list[0];
    return strcmp(h->h_name, "testbox.warpine.example") == 0 && a[0] == 192 && a[1] == 0 && a[2] == 2 && a[3] == 7;
}

static void host_checks(void)
{
    PFN_HNAME gethostbyname = (PFN_HNAME)find("gethostbyname");
    PFN_HADDR gethostbyaddr = (PFN_HADDR)find("gethostbyaddr");
    PFN_SET   sethostent = (PFN_SET)find("sethostent");
    PFN_HENT  gethostent = (PFN_HENT)find("gethostent");
    struct hostent *h;
    int i, seen = 0;
    if (!gethostbyname || !gethostbyaddr || !sethostent || !gethostent) return;

    check("gethostbyname: a name in %ETC%\\HOSTS", is_testbox(gethostbyname("testbox.warpine.example")));
    check("gethostbyname: an alias, any case", is_testbox(gethostbyname("TBOX")));
    h = gethostbyname("tbox");
    check("gethostbyname: every address of the name's entries",
          is_testbox(h) && h->h_addr_list[1] != NULL && (unsigned char)h->h_addr_list[1][3] == 9
          && h->h_addr_list[2] == NULL);
    check("gethostbyname: the entries' other names as aliases",
          h != NULL && h->h_aliases[0] != NULL && strcmp(h->h_aliases[0], "tbox") == 0
          && h->h_aliases[1] != NULL && strcmp(h->h_aliases[1], "www") == 0 && h->h_aliases[2] == NULL);
    h = gethostbyaddr("\300\0\2\7", 4, AF_INET);
    check("gethostbyaddr: an address in %ETC%\\HOSTS", is_testbox(h));
    check("gethostbyaddr: with its aliases", h != NULL && h->h_aliases[0] != NULL
          && strcmp(h->h_aliases[0], "tbox") == 0 && h->h_aliases[1] == NULL);
    h = gethostbyname("localhost");
    check("gethostbyname: other names reach the host's resolver",
          h != NULL && h->h_addr_list[0] != NULL && (unsigned char)h->h_addr_list[0][0] == 127);
    sethostent(0);
    for (i = 0; i < 16 && (h = gethostent()) != NULL; i++) seen += is_testbox(h);
    check("gethostent: walks %ETC%\\HOSTS (its three entries)", i == 3 && seen == 1);
}

static void network_checks(void)
{
    PFN_NNAME getnetbyname = (PFN_NNAME)find("getnetbyname");
    PFN_SET   setnetent = (PFN_SET)find("setnetent");
    PFN_NENT  getnetent = (PFN_NENT)find("getnetent");
    struct netent *n;
    if (!getnetbyname || !setnetent || !getnetent) return;

    n = getnetbyname("warpine-net");
    check("getnetbyname: a network in %ETC%\\NETWORKS", n != NULL && n->n_net == 0x00C63364UL);
    setnetent(0);
    n = getnetent();
    check("getnetent: %ETC%\\NETWORKS's first entry", n != NULL && strcmp(n->n_name, "warpine-net") == 0);
}

static void service_checks(void)
{
    PFN_SNAME getservbyname = (PFN_SNAME)find("getservbyname");
    PFN_SPORT getservbyport = (PFN_SPORT)find("getservbyport");
    PFN_SET   setservent = (PFN_SET)find("setservent");
    PFN_SENT  getservent = (PFN_SENT)find("getservent");
    PFN_HTONS htons = (PFN_HTONS)find("htons");
    struct servent *s;
    if (!getservbyname || !getservbyport || !setservent || !getservent || !htons) return;

    s = getservbyname("warpinesvc", "tcp");
    check("getservbyname: a service in %ETC%\\SERVICES",
          s != NULL && s->s_port == htons(4711) && strcmp(s->s_proto, "tcp") == 0);
    s = getservbyname("wsvc", NULL);
    check("getservbyname: an alias, any protocol", s != NULL && strcmp(s->s_name, "warpinesvc") == 0);
    check("getservbyname: another protocol", getservbyname("warpinesvc", "udp") == NULL);
    check("getservbyname: only %ETC%\\SERVICES answers", getservbyname("ftp", "tcp") == NULL);
    s = getservbyport(htons(4711), "tcp");
    check("getservbyport: a port in %ETC%\\SERVICES", s != NULL && strcmp(s->s_name, "warpinesvc") == 0);
    setservent(0);
    s = getservent();
    check("getservent: %ETC%\\SERVICES's first entry", s != NULL && strcmp(s->s_name, "warpinesvc") == 0);
}

static void protocol_checks(void)
{
    PFN_PNAME getprotobyname = (PFN_PNAME)find("getprotobyname");
    PFN_PNUM  getprotobynumber = (PFN_PNUM)find("getprotobynumber");
    PFN_SET   setprotoent = (PFN_SET)find("setprotoent");
    PFN_PENT  getprotoent = (PFN_PENT)find("getprotoent");
    struct protoent *p;
    if (!getprotobyname || !getprotobynumber || !setprotoent || !getprotoent) return;

    p = getprotobyname("warpproto");
    check("getprotobyname: a protocol in %ETC%\\PROTOCOL", p != NULL && p->p_proto == 99);
    p = getprotobyname("WP");
    check("getprotobyname: its alias", p != NULL && strcmp(p->p_name, "warpproto") == 0
          && p->p_aliases[0] != NULL && strcmp(p->p_aliases[0], "WP") == 0);
    check("getprotobyname: only %ETC%\\PROTOCOL answers", getprotobyname("tcp") == NULL);
    p = getprotobynumber(99);
    check("getprotobynumber: a number in %ETC%\\PROTOCOL", p != NULL && strcmp(p->p_name, "warpproto") == 0);
    setprotoent(0);
    p = getprotoent();
    check("getprotoent: %ETC%\\PROTOCOL's first entry", p != NULL && strcmp(p->p_name, "ip") == 0);
}

int main(void)
{
    char fail[64];
    if (DosLoadModule(fail, sizeof(fail), "TCP32DLL", &tcp) != 0) {
        printf("FAIL  DosLoadModule\n");
        return 1;
    }
    host_checks();
    network_checks();
    service_checks();
    protocol_checks();
    printf("etc_files_test: %d passed, %d failed\n", passed, failed);
    return failed != 0;
}
