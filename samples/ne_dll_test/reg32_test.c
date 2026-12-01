/* reg32_test.c — a 32-bit program registering 16-bit VIO, KBD and MOU
 * subsystems (ADR-0137 addendum): NEREG16's replacement routines (a
 * 16-bit DLL, nereg16.c) get the program's calls, its 32-bit arguments
 * made a 16-bit frame (pointers as 16:16). Built against bsesub32.mk's
 * bsesub.h: direct 32-bit imports. */
#define INCL_VIO
#define INCL_KBD
#define INCL_MOU
#include <os2.h>
#include <stdio.h>

static int failures = 0, checks = 0;

static void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok" : "FAIL", what);
    checks++;
    if (!ok) failures++;
}

int main(void)
{
    KBDINFO ki;
    USHORT row = 0, col = 0, buttons = 0;

    check("VioRegister: an invalid mask", VioRegister("NEREG16", "VIOREPL", 1, 0x200) == 349);
    check("VioRegister(VioWrtTTY, VioGetCurPos)", VioRegister("NEREG16", "VIOREPL", (1UL << 14) | 1UL, 0) == 0);
    check("VioRegister twice: ERROR_VIO_REGISTER", VioRegister("NEREG16", "VIOREPL", 1, 0) == 426);
    check("a swallowed VioWrtTTY returns 0", VioWrtTTY("!hidden32\r\n", 11, 0) == 0);
    check("a passed-on VioWrtTTY", VioWrtTTY("shown32\r\n", 9, 0) == 0);
    check("VioGetCurPos answered through 16:16 pointers", VioGetCurPos(&row, &col, 0) == 0 && row == 7 && col == 9);
    check("VioDeRegister", VioDeRegister() == 0);
    check("VioDeRegister again: ERROR_VIO_DEREGISTER", VioDeRegister() == 404);
    VioGetCurPos(&row, &col, 0);
    check("deregistered: the base VioGetCurPos", !(row == 7 && col == 9));

    check("KbdRegister(KbdGetStatus)", KbdRegister("NEREG16", "KBDREPL", 1UL << 3) == 0);
    ki.cb = sizeof ki;
    check("KbdGetStatus: the routine's error", KbdGetStatus(&ki, 0) == 999);
    check("KbdDeRegister", KbdDeRegister() == 0);

    check("MouRegister(MouGetNumButtons)", MouRegister("NEREG16", "MOUREPL", 1UL) == 0);
    check("MouRegister twice: ERROR_MOUSE_REGISTER", MouRegister("NEREG16", "MOUREPL", 1UL) == 415);
    check("MouGetNumButtons answered by the routine", MouGetNumButtons(&buttons, 0) == 0 && buttons == 7);
    check("MouDeRegister", MouDeRegister() == 0);
    check("MouDeRegister again: ERROR_MOUSE_DEREGISTER", MouDeRegister() == 416);

    printf("reg32_test: done %d/%d\n", checks - failures, checks);
    return failures;
}
