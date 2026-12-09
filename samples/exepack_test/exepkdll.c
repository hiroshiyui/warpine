/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * exepkdll.c - exepack_test's DLL (ADR-0176): its own repeated text and
 * runs, so that packed DLL pages are expanded too. No C runtime.
 */
#define R4(x)   x x x x
#define R16(x)  R4(R4(x))
#define R64(x)  R4(R16(x))
#define R256(x) R4(R64(x))
/* Runs of one value, as object-like macros (an argument with commas
 * would be split): 1500 = 1024 + 256 + 3 * 64 + 16 + 3 * 4. */
#define D4    0x3C, 0x3C, 0x3C, 0x3C,
#define D16   D4 D4 D4 D4
#define D64   D16 D16 D16 D16
#define D256  D64 D64 D64 D64
#define D1024 D256 D256 D256 D256
#define E4    0x7E, 0x7E, 0x7E, 0x7E,
#define E16   E4 E4 E4 E4
#define E64   E16 E16 E16 E16
#define E256  E64 E64 E64 E64
#define E1024 E256 E256 E256 E256
#define D1500 D1024 D256 D64 D64 D64 D16 D4 D4 D4
#define E1500 E1024 E256 E64 E64 E64 E16 E4 E4 E4

static const char phrase[] = R256("OS/2 Warp ");
static const unsigned char runs[3000] = { D1500 E1500 };

const char * __syscall ExpPhrase(void) { return phrase; }
unsigned char __syscall ExpRun(unsigned long i) { return i < sizeof runs ? runs[i] : 0; }
unsigned long __syscall ExpAnswer(void) { return 4242; }
