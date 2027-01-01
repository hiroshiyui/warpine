/* SPDX-License-Identifier: GPL-3.0-or-later */
/* names.c - names, addresses and the resolver. */
#include <stdio.h>
#include <string.h>
#include "socket_errors.h"

/* getaddrinfo and getnameinfo answer their errors. */
#define A(call, error, when, rc) shows(CALLS, #call, "", #error, error, (rc), when)

static void address_infos(void)
{
    struct addrinfo hints, *found;
    char host[NI_MAXHOST], service[NI_MAXSERV];
    struct sockaddr *own = at("127.0.0.1", 0);

    memset(&hints, 0, sizeof hints);
    hints.ai_flags = AI_NUMERICHOST;
    A(getaddrinfo, EAI_NONAME, "a name where an address has to be", getaddrinfo("nobody", NULL, &hints, &found));
    A(getaddrinfo, EAI_NONAME, "neither a name nor a service", getaddrinfo(NULL, NULL, &hints, &found));
    A(getaddrinfo, EAI_FAIL, "no memory for the answer", getaddrinfo("127.0.0.1", NULL, &hints, NOWHERE));
    A(getaddrinfo, EAI_FAIL, "no memory at the hints", getaddrinfo("127.0.0.1", NULL, NOWHERE, &found));
    A(getaddrinfo, EAI_SERVICE, "no such service", getaddrinfo("127.0.0.1", "nosuchservice9", &hints, &found));
    hints.ai_flags = 0x40000000;
    A(getaddrinfo, EAI_BADFLAGS, "a flag that is none", getaddrinfo("127.0.0.1", NULL, &hints, &found));
    hints.ai_flags = 0;
    hints.ai_family = 17;
    A(getaddrinfo, EAI_FAMILY, "no internet family", getaddrinfo("127.0.0.1", NULL, &hints, &found));
    hints.ai_family = AF_INET;
    hints.ai_socktype = 9;
    A(getaddrinfo, EAI_SOCKTYPE, "a type that is none", getaddrinfo("127.0.0.1", NULL, &hints, &found));

    A(getnameinfo, EAI_NONAME, "nothing asked for", getnameinfo(own, sizeof(struct sockaddr_in), NULL, 0, NULL, 0, 0));
    A(getnameinfo, EAI_FAIL, "no memory at the address", getnameinfo(NOWHERE, sizeof(struct sockaddr_in), host, sizeof host, NULL, 0, 0));
    A(getnameinfo, EAI_FAIL, "no memory for the name",
      getnameinfo(own, sizeof(struct sockaddr_in), NOWHERE, NI_MAXHOST, NULL, 0, NI_NUMERICHOST));
    A(getnameinfo, EAI_OVERFLOW, "room for 2 bytes", getnameinfo(own, sizeof(struct sockaddr_in), host, 2, service, 0, NI_NUMERICHOST));
    A(getnameinfo, EAI_FAMILY, "another family", getnameinfo(elsewhere(), sizeof(struct sockaddr_in), host, sizeof host, NULL, 0, 0));
}

static void texts(void)
{
    unsigned char address[16];
    char text[64];
    memset(address, 0, sizeof address);

    S(inet_pton, AFNOSUPPORT, "no internet family", inet_pton(17, "127.0.0.1", address));
    S(inet_pton, FAULT, "no memory for the address", inet_pton(AF_INET, "127.0.0.1", NOWHERE));
    P(inet_ntop, AFNOSUPPORT, "no internet family", inet_ntop(17, address, text, sizeof text));
    P(inet_ntop, FAULT, "no memory at the address", inet_ntop(AF_INET, NOWHERE, text, sizeof text));
    P(inet_ntop, FAULT, "no memory for the text", inet_ntop(AF_INET, address, NOWHERE, sizeof text));
    P(inet_ntop, NOSPC, "room for 2 bytes", inet_ntop(AF_INET, address, text, 2));
    S(gethostname, FAULT, "no memory for the name", gethostname(NOWHERE, 64));
    S(gethostname, INVAL, "room for 1 byte", gethostname(text, 1));
#ifdef __x86_64__
    P(if_indextoname, NXIO, "no such interface", if_indextoname(0x7FFFFFFF, text));
    P(if_indextoname, FAULT, "no memory for the name", if_indextoname(1, NOWHERE));
#else
    TP(inet_neta, MSGSIZE, "room for 2 bytes", inet_neta(0x7F000000UL, text, 2));
    TP(inet_neta, FAULT, "no memory for the text", inet_neta(0x7F000000UL, NOWHERE, sizeof text));
    TP(inet_net_ntop, AFNOSUPPORT, "no internet family", inet_net_ntop(17, address, 8, text, sizeof text));
    TP(inet_net_ntop, FAULT, "no memory at the address", inet_net_ntop(AF_INET, NOWHERE, 8, text, sizeof text));
    TP(inet_net_ntop, FAULT, "no memory for the text", inet_net_ntop(AF_INET, address, 8, NOWHERE, sizeof text));
    TP(inet_net_ntop, MSGSIZE, "room for 2 bytes", inet_net_ntop(AF_INET, address, 8, text, 2));
    TP(inet_net_ntop, INVAL, "33 bits", inet_net_ntop(AF_INET, address, 33, text, sizeof text));
    T(inet_net_pton, AFNOSUPPORT, "no internet family", inet_net_pton(17, "127/8", address, sizeof address));
    T(inet_net_pton, NOENT, "no network", inet_net_pton(AF_INET, "nobody", address, sizeof address));
    T(inet_net_pton, MSGSIZE, "room for 1 byte", inet_net_pton(AF_INET, "192.0.2.0/24", address, 1));
    T(inet_net_pton, FAULT, "no memory for the address", inet_net_pton(AF_INET, "127/8", NOWHERE, sizeof address));
    TP(inet_nsap_ntoa, FAULT, "no memory at the address", inet_nsap_ntoa(4, NOWHERE, text));
    TP(inet_nsap_ntoa, FAULT, "no memory for the text", inet_nsap_ntoa(4, address, NOWHERE));
#endif
}

#ifndef __x86_64__
/* What `tcp_h_errno` gives after a lookup that found nothing. */
#define H(calls, call, error, when, answer) shows(calls, #call, "", #error, error, (answer) == NULL ? tcp_h_errno() : 0, when)
#define Q(call, error, when, rc) shows("", #call, "", #error, error, (rc) == -1 ? tcp_h_errno() : 0, when)

static char nobody[] = "nobody.invalid", tcp[] = "tcp";
static unsigned char documents[4] = { 192, 0, 2, 1 };

static void lookups(void)
{
    /* Found nowhere, whatever name server the host has: none is asked. */
    static char six[] = "::1";
    static char service[] = "nosuchservice9";

    H("", gethostbyname, HOST_NOT_FOUND, "an IPv6 address, which no name of an IPv4 one is", gethostbyname(six));
    P(gethostbyname, HOSTUNREACH, "an IPv6 address, which no name of an IPv4 one is", gethostbyname(six));
    H("tcpip32_", gethostbyname2, HOST_NOT_FOUND, "an IPv6 address, which no name of an IPv4 one is", gethostbyname2(six, AF_INET));
    TP(gethostbyname2, HOSTUNREACH, "an IPv6 address, which no name of an IPv4 one is", gethostbyname2(six, AF_INET));
    TP(gethostbyname2, AFNOSUPPORT, "no internet family", gethostbyname2(six, 17));
    P(gethostbyaddr, AFNOSUPPORT, "another family", gethostbyaddr((char *)documents, 4, 17));
    H("", gethostbyaddr, HOST_NOT_FOUND, "another family", gethostbyaddr((char *)documents, 4, 17));
    P(gethostbyaddr, FAULT, "no memory at the address", gethostbyaddr(NOWHERE, 4, AF_INET));
    P(getservbyname, INVAL, "no such service", getservbyname(service, tcp));
    P(getservbyport, INVAL, "no such service", getservbyport(0, tcp));
}

/* In a program of this one's whose ETC is the folder this one wrote a
 * RESOLV2 to, with a name server that does not answer: an address no single
 * machine has, so that it is so wherever this runs. */
void unanswered(void)
{
    static char domain[] = "invalid";
    /* A label of 64 letters, one more than a name may have. */
    static char unasked[] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.invalid";
    unsigned char answer[512], query[512];
    int n;

    H("", gethostbyname, TRY_AGAIN, "a name server that does not answer", gethostbyname(nobody));
    H("tcpip32_", gethostbyname2, TRY_AGAIN, "a name server that does not answer", gethostbyname2(nobody, AF_INET));
    H("", gethostbyaddr, TRY_AGAIN, "a name server that does not answer", gethostbyaddr((char *)documents, 4, AF_INET));
    n = res_mkquery(0, nobody, 1, 1, NULL, 0, NULL, (char *)query, sizeof query);
    needs("res_mkquery", n > 0);
    S(res_send, TIMEDOUT, "a name server that does not answer", res_send((char *)query, n, (char *)answer, sizeof answer));
    S(res_query, TIMEDOUT, "a name server that does not answer", res_query(nobody, 1, 1, answer, sizeof answer));
    Q(res_query, TRY_AGAIN, "a name server that does not answer", res_query(nobody, 1, 1, answer, sizeof answer));
    Q(res_query, NO_RECOVERY, "a label of 64 letters", res_query(unasked, 1, 1, answer, sizeof answer));
    S(res_search, TIMEDOUT, "a name server that does not answer", res_search(nobody, 1, 1, answer, sizeof answer));
    Q(res_search, TRY_AGAIN, "a name server that does not answer", res_search(nobody, 1, 1, answer, sizeof answer));
    Q(res_search, NO_RECOVERY, "a label of 64 letters", res_search(unasked, 1, 1, answer, sizeof answer));
    S(res_querydomain, TIMEDOUT, "a name server that does not answer", res_querydomain(tcp, domain, 1, 1, answer, sizeof answer));
    Q(res_querydomain, TRY_AGAIN, "a name server that does not answer", res_querydomain(tcp, domain, 1, 1, answer, sizeof answer));
    Q(res_querydomain, NO_RECOVERY, "a label of 64 letters", res_querydomain(unasked, domain, 1, 1, answer, sizeof answer));
}

static void lookups_unanswered(void)
{
    static char environment[] = "ETC=C:\\SOCKERR\0";
    CHAR args[CCHMAXPATH + 16], program[CCHMAXPATH], fail[40];
    RESULTCODES result = { 0, 0 };
    PTIB tib;
    PPIB pib;
    FILE *servers;
    int n;

    DosGetInfoBlocks(&tib, &pib);
    DosQueryModuleName(pib->pib_hmte, sizeof program, program);
    n = sprintf(args, "%s", program) + 1;
    n += sprintf(args + n, "unanswered") + 1;
    args[n] = 0;
    DosCreateDir((PSZ)"C:\\SOCKERR", NULL);
    servers = fopen("C:\\SOCKERR\\RESOLV2", "w");
    needs("RESOLV2", servers != NULL);
    if (servers == NULL) return;
    fputs("nameserver 255.255.255.255\n", servers);
    fclose(servers);
    fflush(stdout);
    needs("the program for RESOLV2", DosExecPgm(fail, sizeof fail, EXEC_SYNC, (PSZ)args, (PSZ)environment, &result, (PSZ)program) == NO_ERROR
          && result.codeResult == 0);
    remove("C:\\SOCKERR\\RESOLV2");
    DosDeleteDir((PSZ)"C:\\SOCKERR");
}
#endif

void names(void)
{
    address_infos();
    texts();
#ifndef __x86_64__
    lookups();
    lookups_unanswered();
#endif
}
