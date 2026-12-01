/* nereg16.c — replacement routines for registered VIO, KBD and MOU
 * subsystems (ne_dll_test, ADR-0137). The router calls a routine far with
 * the program's frame below four values: its return address, the
 * caller's DS, a near pointer and the function's index; the routine
 * returns with the stack as it got it (cdecl, far): AX 0 ends the call
 * with 0, -1 passes it on to the base subsystem, another value is the
 * call's error. */
#define INCL_VIO
#define INCL_KBD
#define INCL_MOU
#include <os2.h>

#define PASS_ON 0xFFFF
#define VIO_GETCURPOS 3     /* VioRegister's index numbers */
#define VIO_WRTTTY 17
#define KBD_GETSTATUS 3     /* KbdRegister's mask bit */
#define MOU_GETNUMBUTTONS 0 /* MouRegister's function code */

static int calls = 0;

/* The program's arguments, Pascal: the last one first. */
#define ARGS(ret) ((USHORT far *)(&(ret) + 1))

unsigned far cdecl _loadds VioRepl(USHORT ds, USHORT nearp, USHORT index, ULONG ret)
{
    USHORT far *a = ARGS(ret);
    calls++;
    if (index == VIO_WRTTTY) {
        /* VioWrtTTY(pch, cb, hvio): a, after hvio, cb, then pch. */
        char far *pch = *(char far * far *)(a + 2);
        if (pch[0] == '!') return 0;      /* swallowed */
        VioWrtTTY("[repl] ", 7, 0);       /* reaches the base subsystem */
        return PASS_ON;
    }
    if (index == VIO_GETCURPOS) {
        /* VioGetCurPos(prow, pcol, hvio) */
        **(USHORT far * far *)(a + 3) = 7;
        **(USHORT far * far *)(a + 1) = 9;
        return 0;
    }
    return PASS_ON;
}

unsigned far cdecl _loadds KbdRepl(USHORT ds, USHORT nearp, USHORT index, ULONG ret)
{
    calls++;
    return index == KBD_GETSTATUS ? 999 : PASS_ON;
}

unsigned far cdecl _loadds MouRepl(USHORT ds, USHORT nearp, USHORT index, ULONG ret)
{
    USHORT far *a = ARGS(ret);
    calls++;
    if (index == MOU_GETNUMBUTTONS) {
        /* MouGetNumButtons(pcButtons, hmou) */
        **(USHORT far * far *)(a + 1) = 7;
        return 0;
    }
    return PASS_ON;
}

int far pascal _loadds ReplCalls(void) { return calls; }
