/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * abuse.h - what api_abuse's parts share (ADR-0244)
 */
#ifndef ABUSE_H
#define ABUSE_H

#define INCL_BASE
#define INCL_PM
#define INCL_REXXSAA
#define ABUSE_HEADERS
#include "calls.inc"
#undef ABUSE_HEADERS
#include <os2im.h>
#include <setjmp.h>

#define PAGE      0x1000
#define MAX_ARGS  14
#define MAX_WORDS (MAX_ARGS + 6)    /* a 64-bit value takes two in 32-bit code */
#define KEPT      4                 /* handles kept of a kind */

/* What an argument is. */
enum { K_VALUE = 1, K_SIZE, K_FLAGS, K_TIME, K_WIDE, K_HANDLE, K_TEXT, K_INPUT, K_DATA, K_HANDLE_OUT, K_POINTER_OUT, K_FUNCTION, K_PAIR };
/* What a call answers. */
enum { R_NONE, R_CODE, R_VALUE, R_HANDLE, R_POINTER, R_INDEX };
enum { M_DOSCALLS, M_QUECALLS, M_NLS, M_MSG, M_UCONV, M_LIBUNI, M_SESMGR, M_WARPINE, M_KBDCALLS, M_VIOCALLS, M_MOUCALLS,
       M_SO32DLL, M_TCP32DLL, M_TCPIP32, M_TCPIP64, M_PMWIN, M_PMGPI, M_PMSHAPI, M_PMSPL, M_PMCTLS, M_PMDRAG, M_PMMERGE, M_HELPMGR, M_MESSAGES, M_COUNT };

/* The kinds of handles: the headers', then the program's own. */
enum {
    T_NONE,
#define ABUSE_HANDLES
#define H(name) T_##name,
#include "calls.inc"
#undef H
#undef ABUSE_HANDLES
    T_PFILE,        /* a file of DosProtectOpen's */
    T_IOFILE,       /* a file for asynchronous I/O alone: a request may make it long */
    T_MEMORY,       /* a block of DosAllocMem's */
    T_SHARED,       /* a block of DosAllocSharedMem's */
    T_LISTENER,     /* a TCP socket that listens on the loopback */
    T_FRESH,        /* a TCP socket no call was made on */
    T_FRAME,        /* a standard window's frame */
    T_PROC,         /* a window procedure */
    T_DRAGINFO,     /* what DrgAllocDraginfo gives, its item set */
    T_DRAGXFER,     /* what DrgAllocDragtransfer gives */
    T_MENU,         /* a menu window with one item */
    T_HELP,         /* a help instance */
    /* A window of each of PM's control classes, with something in it. */
    T_BUTTON, T_STATIC, T_ENTRY, T_LIST, T_COMBO, T_MLE, T_SCROLL, T_SPIN, T_CONTAINER, T_NOTEBOOK, T_SLIDER, T_CIRCULAR, T_VALUESET, T_TITLEBAR,
    T_RECORD,       /* a record in the container */
    T_NEWRECORD,    /* one that is in none */
    T_FIELD,        /* a column of its */
    T_NEWFIELD,     /* one that is in none */
    T_BOOKPAGE,     /* a page of the notebook */
    T_IMWINDOW,     /* the input method's window */
    T_COUNT
};

typedef ULONG_PTR (APIENTRY *ABUSEFN)(ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR,
                                      ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR);

typedef struct {
    unsigned char kind, thing;
    unsigned short size;            /* of what it points to; 0: not said */
    const char *name;
} ARG;

typedef struct {
    const char *name;
    ABUSEFN fn;
    unsigned char module, result, thing, argc;
    ARG arg[MAX_ARGS];
    unsigned short message;         /* sent to a window of the kind, in place of a call */
    unsigned char window;
} CALL;

/* The things a thread works with: those that are there, and those that
 * were ended, which are the best of wrong handles. */
typedef struct {
    ULONG_PTR live[T_COUNT][KEPT];
    ULONG_PTR gone[T_COUNT][KEPT];
    ULONG lock;
} THINGS;

/* One thread that makes calls. */
typedef struct {
    ULONG tid;
    unsigned char *arena;           /* a slot for each argument, a hole behind each */
    THINGS *things;
    unsigned long long seed;
    jmp_buf back;                   /* out of an exception in a call */
    volatile int guarded;
    volatile ULONG since;           /* when the call now being made began; 0: none */
    volatile ULONG_PTR socket;      /* what a socket call now being made works on; 0: none */
    const char *volatile making;
    int which_arg, which_way;       /* what is wrong about it */
    ULONG step, calls, good, raised;
    ULONG_PTR answer;               /* of the last call */
    int pm;
    int clipboard;                  /* this thread may have it open */
    HAB hab;
    HMQ hmq;
} THREAD;

/* things.c: making and ending what calls need. */
ULONG_PTR make_thing(THREAD *t, int kind);
int still_there(THREAD *t, int kind, ULONG_PTR h);
void end_thing(THREAD *t, int kind, ULONG_PTR h);
int set_up_things(void);
void make_files(void);
extern unsigned char *io_buffer;        /* IO_BYTES of asynchronous I/O, nothing behind them */
#define IO_BYTES 16
extern volatile ULONG_PTR nothing_calls;
ULONG_PTR APIENTRY nothing(void);

/* pm_things.c: the same for the PM's, in api_abuse_pm. */
#ifdef ABUSE_PM
void start_pm(THREAD *t);
void end_pm(THREAD *t);
void pump(THREAD *t);
void end_waiting(THREAD *t);
ULONG_PTR make_pm_thing(THREAD *t, int kind);
int pm_still_there(THREAD *t, int kind, ULONG_PTR h);
void end_pm_thing(THREAD *t, int kind, ULONG_PTR h);
int is_control(int kind);
#else
#define start_pm(t) ((void)(t))
#define end_pm(t) ((void)(t))
#define pump(t) ((void)(t))
#define make_pm_thing(t, kind) 0
#define pm_still_there(t, kind, h) 1
#define end_pm_thing(t, kind, h) ((void)0)
#endif

/* witness.c: a program beside it that does no wrong. */
int witness(ULONG ms);

/* api_abuse.c */
ULONG_PTR thing(THREAD *t, int kind);
ULONG now_ms(void);
void fail(const char *what, const THREAD *t);

#define SELF "API_ABUSE.EXE"
#define THE_FILE "ABUSE.DAT"

#endif
