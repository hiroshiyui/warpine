/* SPDX-License-Identifier: GPL-3.0-or-later */
/* socket_errors.c - every error the socket calls give that a program can
 * provoke without another machine, a line each (ADR-0251 decision 1). The
 * lines and targets/call_errors.toml say the same, which the integration
 * test checks at both widths. */
#include <stdio.h>
#include <string.h>
#include "socket_errors.h"

static int shown, failures;

void shows(const char *calls, const char *call, const char *errors, const char *error, long want, long got, const char *when)
{
    if (got == want) { shown++; printf("ok   %s%s %s%s: %s\n", calls, call, errors, error, when); }
    else { failures++; printf("FAIL %s%s %s%s: %s: gave %ld\n", calls, call, errors, error, when, got); }
}

void needs(const char *what, int worked)
{
    if (worked) return;
    failures++;
    printf("FAIL needs %s: %d\n", what, sock_errno());
}

long failed(long rc) { return rc == -1 ? (long)sock_errno() : 0; }
long no(const void *answer) { return answer == NULL ? (long)sock_errno() : 0; }

struct sockaddr *at(const char *ip, u_short port)
{
    static struct sockaddr_in address;
    memset(&address, 0, sizeof address);
    address.sin_family = AF_INET;
    address.sin_port = port;
    needs("an address", inet_pton(AF_INET, ip, &address.sin_addr) == 1);
    return (struct sockaddr *)&address;
}

struct sockaddr *elsewhere(void)
{
    struct sockaddr *address = at("127.0.0.1", 0);
    address->sa_family = 17;
    return address;
}

u_short port_of(int s)
{
    struct sockaddr_in address;
    LENGTH len = sizeof address;
    needs("getsockname", getsockname(s, (struct sockaddr *)&address, &len) == 0);
    return address.sin_port;
}

int bound(int type)
{
    int s = socket(AF_INET, type, 0);
    needs("socket", s != -1);
    needs("bind", bind(s, AT("127.0.0.1", 0)) == 0);
    return s;
}

int listener(int backlog)
{
    int s = bound(SOCK_STREAM);
    needs("listen", listen(s, backlog) == 0);
    return s;
}

void connected(int pair[2])
{
    int l = listener(1);
    pair[0] = socket(AF_INET, SOCK_STREAM, 0);
    needs("connect", connect(pair[0], AT("127.0.0.1", port_of(l))) == 0);
    pair[1] = accept(l, NULL, NULL);
    needs("accept", pair[1] != -1);
    soclose(l);
}

void blocking(int s, int on)
{
    int off = !on;
#ifdef __x86_64__
    needs("FIONBIO", ioctl(s, FIONBIO, &off) == 0);
#else
    needs("FIONBIO", ioctl(s, FIONBIO, (char *)&off, sizeof off) == 0);
#endif
}

int connecting(int *full, int more[2])
{
    int s, rc;
    /* Room for one, which the first takes, and the second is the one on its
     * way: the host may take one more than it is told. */
    *full = listener(0);
    for (s = 0; s < 2; s++) {
        more[s] = socket(AF_INET, SOCK_STREAM, 0);
        blocking(more[s], 0);
        rc = connect(more[s], AT("127.0.0.1", port_of(*full)));
        needs("connect", rc == 0 || sock_errno() == CODE(INPROGRESS));
    }
    s = socket(AF_INET, SOCK_STREAM, 0);
    blocking(s, 0);
    return s;
}

void fill(int s)
{
    static char data[65536];
    /* Again once the other side has taken what was on its way. */
    while (send(s, data, sizeof data, 0) != -1) {
        while (send(s, data, sizeof data, 0) != -1) { }
        DosSleep(50);
    }
    needs("a full stream", sock_errno() == CODE(WOULDBLOCK));
}

int main(int argc, char **argv)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
#ifndef __x86_64__
    sock_init();
    if (argc > 1 && strcmp(argv[1], "unanswered") == 0) {
        unanswered();
        return failures ? 1 : 0;
    }
#else
    (void)argc;
    (void)argv;
#endif
    streams();
    datagrams();
    modes();
    names();
    printf("socket_errors: done, %d shown, %d failed\n", shown, failures);
    return failures ? 1 : 0;
}
