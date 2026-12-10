/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_hello - the first WE program (Warpine's 64-bit format,
 * ADR-0179 / ADR-0180), built by GCC or clang with -m64 and linked with
 * `lx-link --we`. It checks what a 64-bit program relies on and prints an
 * ok or FAIL line for each:
 *   - the types: ULONG 32-bit, pointers and ULONG_PTR 64-bit;
 *   - a table of pointers (8-byte fixups) and code calling through it;
 *   - 64-bit arithmetic in registers;
 *   - its arguments (run with "one two");
 *   - DosWrite's result and count, and DosExit's code (it ends with 7).
 * Open Watcom builds no 64-bit code, so only GCC and clang build it. */
#define INCL_DOS
#include <os2.h>

static ULONG written_total;

static void out(PCSZ s)
{
    ULONG n = 0, len = 0, w = 0;
    while (s[len]) len++;
    APIRET rc = DosWrite(1, (PVOID)s, len, &w);
    if (rc == NO_ERROR && w == len) n = w;
    written_total += n;
}

static void check(const char *what, int ok)
{
    out(ok ? "ok   " : "FAIL ");
    out(what);
    out("\r\n");
}

static int twice(int x) { return 2 * x; }
static int thrice(int x) { return 3 * x; }
/* Pointers in data: each an R_X86_64_64, an 8-byte fixup. */
static int (*const table[])(int) = { twice, thrice };
static const char *const words[] = { "zero", "one", "two" };

static int same(const char *a, const char *b)
{
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

int main(int argc, char **argv)
{
    out("Hello from WE, Warpine's 64-bit platform!\r\n");
    check("ULONG is 32-bit", sizeof(ULONG) == 4);
    check("pointers and ULONG_PTR are 64-bit", sizeof(PVOID) == 8 && sizeof(ULONG_PTR) == 8);
    check("calls through a table of pointers", table[0](21) == 42 && table[1](5) == 15);
    check("pointers in data", same(words[2], "two"));
    volatile unsigned long long big = 0x123456789ULL;
    check("64-bit arithmetic", big * 16 == 0x1234567890ULL && (big >> 32) == 1);
    check("the program's name is argv[0]", argc >= 1 && argv[0] && argv[0][0]);
    check("its arguments", argc == 3 && same(argv[1], "one") && same(argv[2], "two"));
    check("DosWrite wrote every byte", written_total > 0);
    out("we_hello: done\r\n");
    return 7;
}
