// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * cxx_tls_test - C++ thread_local objects in a WE program (ADR-0248), by
 * g++ and clang++. It prints an ok or FAIL line for each check:
 *   - each thread makes its own at its first use, in this file, in a
 *     function and in another file;
 *   - a thread that returns, or calls DosExit( EXIT_THREAD ), destroys them,
 *     the newest first, on that thread; one that is killed does not;
 *   - an object made by another's destructor is destroyed too;
 *   - DosFreeModule destroys what the calling thread has in the DLL;
 *   - exit() destroys the first thread's before the static ones, more of
 *     them than any fixed list holds.
 */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "counted.h"

static int failed;
static void check(bool ok, const char *what)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) failed++;
}

static TID self()
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    return tib->tib_ptib2->tib2_ultid;
}

// What came and went, in order: a small letter made, its capital gone.
static char said[32];
static TID gone_on;
static void say(char c) { said[strlen(said)] = c; }

Counted::Counted(char name) : name(name) { say(name); }
Counted::~Counted()
{
    say((char)(name - 'a' + 'A'));
    gone_on = self();
}

// Its destructor is the first use of another object.
static Counted &last()
{
    static thread_local Counted object{'l'};
    return object;
}
struct UsesLast {
    bool used = false;
    ~UsesLast() { if (used) last().uses++; }
};

static thread_local Counted here{'h'};
static thread_local UsesLast uses_last;

static int in_function()
{
    static thread_local Counted object{'f'};
    return ++object.uses;
}

static bool first_uses;
static void use_all()
{
    first_uses = ++here.uses == 1 && in_function() == 1 && in_function() == 2 && ++elsewhere.uses == 1;
}

static void APIENTRY returns(ULONG_PTR) { use_all(); }
static void APIENTRY exits(ULONG_PTR) { use_all(); DosExit(EXIT_THREAD, 0); }
static void APIENTRY makes_more(ULONG_PTR) { uses_last.used = true; }
static volatile bool waiting;
static void APIENTRY is_killed(ULONG_PTR)
{
    use_all();
    waiting = true;
    for (;;) DosSleep(10);
}

static TID run(void (APIENTRY *f)(ULONG_PTR), bool kill = false)
{
    TID tid = 0;
    memset(said, 0, sizeof said);
    DosCreateThread(&tid, f, 0, CREATE_READY, 0x10000);
    if (kill) {
        while (!waiting) DosSleep(5);
        DosKillThread(tid);
    }
    DosWaitThread(&tid, DCWW_WAIT);
    return tid;
}

// The objects of a file are made together, at the first use of one.
static bool made_and_gone(const char *s)
{
    return !strcmp(s, "hfeEFH");
}

// More static objects than the 128 a fixed list once had.
static int statics_gone;
struct Static { ~Static() { statics_gone++; } };
static const int STATICS = 300;
template <int N> struct Many { Many<N - 1> rest; static Static *one() { static Static object; return &object; } Many() { one(); } };
template <> struct Many<0> {};

// Made first, so it goes last: after the thread's object and the others.
struct Last {
    ~Last()
    {
        check(!strcmp(said, "hH"), "exit() destroys the first thread's objects, before the static ones");
        check(statics_gone == STATICS, "and every static one");
        printf("cxx_tls_test: %s\n", failed ? "failed" : "done");
        fflush(stdout);
        if (failed) _Exit(1);
    }
};
static Last the_last;

int main()
{
    TID tid = run(returns);
    check(first_uses, "a thread makes its own objects at their first use");
    check(made_and_gone(said) && gone_on == tid, "a thread that returns destroys them, the newest first");
    tid = run(exits);
    check(first_uses && made_and_gone(said) && gone_on == tid, "so does one that calls DosExit");
    run(makes_more);
    check(strchr(said, 'l') && strchr(said, 'L'), "one made by a destructor is destroyed too");
    run(is_killed, true);
    check(!strcmp(said, "hfe"), "one that is killed does not");

    HMODULE module = 0;
    char object[64], told = 0;
    void (*use_object)(char *) = nullptr;
    DosLoadModule((PSZ)object, sizeof object, (PCSZ)"CXXTLSD", &module);
    DosQueryProcAddr(module, 0, (PCSZ)"use_object", (PFN *)&use_object);
    if (use_object) use_object(&told);
    check(use_object && told == 0 && DosFreeModule(module) == NO_ERROR && told == 'd',
          "a DLL that is freed destroys the calling thread's object in it");

    Many<STATICS> many;
    (void)many;
    memset(said, 0, sizeof said);
    here.uses++;
    exit(0);
}
