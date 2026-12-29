/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pipes.c - the errors of the calls on named pipes. Both ends are in this
 * program; a thread answers, or does not, where a call waits for it. */
#include <stdio.h>
#include <string.h>
#include "kernel_errors.h"

#define PIPE(name) ((PSZ)"\\PIPE\\ERRORS\\" name)
#define MESSAGES   (NP_NOWAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1)
#define ROOM       512
#define NO_HANDLE  0x6FFFUL
#define NO_BITS    0x00F0UL
#define STACK      16384

/* A page no thread can write: reserved, not committed. */
static PULONG no_page;
/* The ends of the pipe at hand. */
static HPIPE server, client;

/* A pipe `name` with both its ends; the client reads messages. */
static void both_ends(PSZ name, ULONG access)
{
    ULONG action;
    needs("DosCreateNPipe", DosCreateNPipe(name, &server, access, MESSAGES, ROOM, ROOM, 0));
    DosConnectNPipe(server);
    needs("DosOpen", DosOpen(name, &client, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                             OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL));
    needs("DosConnectNPipe", DosConnectNPipe(server));
    needs("DosSetNPHState", DosSetNPHState(client, NP_WAIT | NP_READMODE_MESSAGE));
}

static void close_both(void) { DosClose(client); DosClose(server); }

static TID thread(PFNTHREAD what)
{
    TID tid = 0;
    needs("DosCreateThread", DosCreateThread(&tid, what, 0, CREATE_READY, STACK));
    return tid;
}

/* The question asked of the server, once it is there. */
static void wait_for_question(void)
{
    CHAR question[ROOM];
    ULONG n;
    while (DosConnectNPipe(server) != NO_ERROR) DosSleep(5);
    while (DosRead(server, question, sizeof question, &n) == ERROR_NO_DATA) DosSleep(5);
}

static void APIENTRY answers(ULONG_PTR unused)   { ULONG n; (void)unused; wait_for_question(); DosWrite(server, "too much", 8, &n); }
static void APIENTRY hangs_up(ULONG_PTR unused)  { (void)unused; wait_for_question(); DosDisConnectNPipe(server); }
static void APIENTRY reads(ULONG_PTR unused)     { CHAR c; ULONG n; (void)unused; DosRead(client, &c, 1, &n); }

static ULONG ask(HPIPE h)
{
    CHAR answer[4];
    ULONG n;
    return DosTransactNPipe(h, "?", 1, answer, sizeof answer, &n);
}

static ULONG call(PSZ name)
{
    CHAR answer[4];
    ULONG n;
    return DosCallNPipe(name, "?", 1, answer, sizeof answer, &n, 50);
}

static ULONG peek(HPIPE h)
{
    CHAR c;
    ULONG n, state;
    AVAILDATA there;
    return DosPeekNPipe(h, &c, 1, &n, &there, &state);
}

/* The server's side: made, listening, connected. */
static void making(void)
{
    HPIPE h;

    E(DosCreateNPipe, ERROR_PATH_NOT_FOUND, "a name outside \\PIPE", DosCreateNPipe((PSZ)"\\ERRORS\\A", &h, NP_ACCESS_DUPLEX, MESSAGES, ROOM, ROOM, 0));
    E(DosCreateNPipe, ERROR_INVALID_PARAMETER, "a reserved bit", DosCreateNPipe(PIPE("A"), &h, NO_BITS, MESSAGES, ROOM, ROOM, 0));
    both_ends(PIPE("A"), NP_ACCESS_DUPLEX);
    E(DosCreateNPipe, ERROR_PIPE_BUSY, "one instance more than the first one allows", DosCreateNPipe(PIPE("A"), &h, NP_ACCESS_DUPLEX, MESSAGES, ROOM, ROOM, 0));
    E(DosConnectNPipe, ERROR_BAD_PIPE, "the client's end", DosConnectNPipe(client));
    E(DosDisConnectNPipe, ERROR_BAD_PIPE, "the client's end", DosDisConnectNPipe(client));
    DosClose(client);
    E(DosConnectNPipe, ERROR_BROKEN_PIPE, "the client went, and was not disconnected", DosConnectNPipe(server));
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    E(DosConnectNPipe, ERROR_PIPE_NOT_CONNECTED, "no client yet, and the end does not wait", DosConnectNPipe(server));
    DosClose(server);
}

/* What tells of a pipe and sets its state. */
static void states(void)
{
    ULONG state;
    BYTE info[64];
    TID tid;

    both_ends(PIPE("B"), NP_ACCESS_DUPLEX);
    E(DosQueryNPHState, ERROR_BAD_PIPE, "no such handle", DosQueryNPHState(NO_HANDLE, &state));
    E(DosQueryNPHState, ERROR_INVALID_PARAMETER, "no memory for the answer", DosQueryNPHState(client, no_page));
    E(DosSetNPHState, ERROR_BAD_PIPE, "no such handle", DosSetNPHState(NO_HANDLE, NP_WAIT));
    E(DosSetNPHState, ERROR_INVALID_PARAMETER, "a reserved bit", DosSetNPHState(client, NO_BITS));
    tid = thread(reads);
    DosSleep(200);
    E(DosSetNPHState, ERROR_PIPE_BUSY, "a thread waits on the end", DosSetNPHState(client, NP_NOWAIT));
    DosWrite(server, "x", 1, &state);
    DosWaitThread(&tid, DCWW_WAIT);
    E(DosQueryNPipeInfo, ERROR_BAD_PIPE, "no such handle", DosQueryNPipeInfo(NO_HANDLE, 1, info, sizeof info));
    E(DosQueryNPipeInfo, ERROR_INVALID_LEVEL, "level 3", DosQueryNPipeInfo(client, 3, info, sizeof info));
    E(DosQueryNPipeInfo, ERROR_BUFFER_OVERFLOW, "no room for the name", DosQueryNPipeInfo(client, 1, info, 8));
    E(DosPeekNPipe, ERROR_BAD_PIPE, "no such handle", peek(NO_HANDLE));
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    E(DosPeekNPipe, ERROR_PIPE_NOT_CONNECTED, "the server disconnected the client", peek(client));
    E(DosQueryNPHState, ERROR_PIPE_NOT_CONNECTED, "the server disconnected the client", DosQueryNPHState(client, &state));
    E(DosSetNPHState, ERROR_PIPE_NOT_CONNECTED, "the server disconnected the client", DosSetNPHState(client, NP_WAIT));
    close_both();
    both_ends(PIPE("C"), NP_ACCESS_INBOUND);
    E(DosPeekNPipe, ERROR_ACCESS_DENIED, "the client of an inbound pipe", peek(client));
    E(DosTransactNPipe, ERROR_ACCESS_DENIED, "the client of an inbound pipe", ask(client));
    close_both();
}

/* A question and its answer in one call. */
static void questions(void)
{
    ULONG n;
    TID tid;

    both_ends(PIPE("D"), NP_ACCESS_DUPLEX);
    E(DosTransactNPipe, ERROR_BAD_PIPE, "no such handle", ask(NO_HANDLE));
    needs("DosSetNPHState", DosSetNPHState(client, NP_WAIT | NP_READMODE_BYTE));
    E(DosTransactNPipe, ERROR_BAD_FORMAT, "an end that reads bytes", ask(client));
    needs("DosSetNPHState", DosSetNPHState(client, NP_WAIT | NP_READMODE_MESSAGE));
    DosWrite(server, "x", 1, &n);
    E(DosTransactNPipe, ERROR_PIPE_BUSY, "an earlier message is not read yet", ask(client));
    reads(0);
    tid = thread(answers);
    E(DosTransactNPipe, ERROR_MORE_DATA, "an answer longer than the buffer", ask(client));
    DosWaitThread(&tid, DCWW_WAIT);
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    E(DosTransactNPipe, ERROR_PIPE_NOT_CONNECTED, "the server's end without a client", ask(server));
    close_both();
    both_ends(PIPE("E"), NP_ACCESS_DUPLEX);
    DosClose(server);
    E(DosTransactNPipe, ERROR_BROKEN_PIPE, "the other end is closed", ask(client));
    DosClose(client);
    both_ends(PIPE("F"), NP_ACCESS_DUPLEX);
    DosWrite(client, "unread", 6, &n);
    DosClose(server);
    E(DosTransactNPipe, ERROR_DISCARDED, "the other end closed without reading everything", ask(client));
    E(DosWrite, ERROR_DISCARDED, "the other end closed without reading everything", DosWrite(client, "x", 1, &n));
    DosClose(client);
}

/* The same, with the pipe opened and closed too. */
static void calls(void)
{
    TID tid;

    E(DosWaitNPipe, ERROR_BAD_PIPE, "a name outside \\PIPE", DosWaitNPipe((PSZ)"\\ERRORS\\A", 10));
    E(DosWaitNPipe, ERROR_FILE_NOT_FOUND, "nobody serves the name", DosWaitNPipe(PIPE("NONE"), 10));
    E(DosCallNPipe, ERROR_FILE_NOT_FOUND, "nobody serves the name", call(PIPE("NONE")));
    both_ends(PIPE("G"), NP_ACCESS_DUPLEX);
    E(DosWaitNPipe, ERROR_SEM_TIMEOUT, "the one instance has its client", DosWaitNPipe(PIPE("G"), 10));
    E(DosCallNPipe, ERROR_INTERRUPT, "the one instance has its client", call(PIPE("G")));
    DosClose(client);
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    E(DosCallNPipe, ERROR_PIPE_BUSY, "the server does not listen", call(PIPE("G")));
    DosConnectNPipe(server);
    tid = thread(answers);
    E(DosCallNPipe, ERROR_MORE_DATA, "an answer longer than the buffer", call(PIPE("G")));
    DosWaitThread(&tid, DCWW_WAIT);
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    DosConnectNPipe(server);
    tid = thread(hangs_up);
    E(DosCallNPipe, ERROR_PIPE_NOT_CONNECTED, "the server disconnects instead of answering", call(PIPE("G")));
    DosWaitThread(&tid, DCWW_WAIT);
    DosClose(server);
    needs("DosCreateNPipe", DosCreateNPipe(PIPE("H"), &server, NP_ACCESS_OUTBOUND, MESSAGES, ROOM, ROOM, 0));
    DosConnectNPipe(server);
    E(DosCallNPipe, ERROR_ACCESS_DENIED, "an outbound pipe", call(PIPE("H")));
    DosClose(server);
    needs("DosCreateNPipe", DosCreateNPipe(PIPE("I"), &server, NP_ACCESS_DUPLEX, NP_NOWAIT | NP_TYPE_BYTE | 1, ROOM, ROOM, 0));
    DosConnectNPipe(server);
    E(DosCallNPipe, ERROR_BAD_FORMAT, "a pipe of bytes", call(PIPE("I")));
    DosClose(server);
}

/* The semaphores a pipe posts. */
static void pipe_semaphores(void)
{
    HEV event;
    HMTX mutex;
    PIPESEMSTATE state[4];

    needs("DosCreateEventSem", DosCreateEventSem(NULL, &event, DC_SEM_SHARED, FALSE));
    needs("DosCreateMutexSem", DosCreateMutexSem(NULL, &mutex, 0, FALSE));
    both_ends(PIPE("J"), NP_ACCESS_DUPLEX);
    E(DosSetNPipeSem, ERROR_INVALID_HANDLE, "no such handle", DosSetNPipeSem(NO_HANDLE, (HSEM)event, 1));
    E(DosSetNPipeSem, ERROR_BAD_PIPE, "the console", DosSetNPipeSem(1, (HSEM)event, 1));
    E(DosSetNPipeSem, ERROR_INVALID_PARAMETER, "a key over 65535", DosSetNPipeSem(client, (HSEM)event, 65536));
    E(DosSetNPipeSem, ERROR_SEM_NOT_FOUND, "a mutex", DosSetNPipeSem(client, (HSEM)mutex, 1));
    needs("DosSetNPipeSem", DosSetNPipeSem(client, (HSEM)event, 1));
    E(DosQueryNPipeSemState, ERROR_INVALID_PARAMETER, "a mutex", DosQueryNPipeSemState((HSEM)mutex, state, sizeof state));
    E(DosQueryNPipeSemState, ERROR_BUFFER_OVERFLOW, "room for one record", DosQueryNPipeSemState((HSEM)event, state, sizeof state[0]));
    needs("DosDisConnectNPipe", DosDisConnectNPipe(server));
    E(DosSetNPipeSem, ERROR_PIPE_NOT_CONNECTED, "the server disconnected the client", DosSetNPipeSem(client, (HSEM)event, 1));
    close_both();
    DosCloseEventSem(event);
    DosCloseMutexSem(mutex);
}

void pipes(void)
{
    PVOID page;
    needs("DosAllocMem", DosAllocMem(&page, 4096, PAG_READ | PAG_WRITE));
    no_page = page;
    making();
    states();
    questions();
    calls();
    pipe_semaphores();
    DosFreeMem(page);
}
