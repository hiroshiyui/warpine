/* SPDX-License-Identifier: GPL-3.0-or-later */
/* fenv.h - Warpine's small C runtime (ADR-0100 addendum 2026-12-11 (3)):
 * the floating-point environment (ISO C99 7.6) over the x87's control
 * and status words, and SSE's MXCSR in WE programs, whose float and
 * double arithmetic is SSE's. The exception bits and rounding modes are
 * the x87's own encodings (as glibc's x86 headers give them too). */
#ifndef WARPINE_FENV_H
#define WARPINE_FENV_H

#ifdef __cplusplus
extern "C" {
#endif

#define FE_INVALID    0x01
#define FE_DIVBYZERO  0x04
#define FE_OVERFLOW   0x08
#define FE_UNDERFLOW  0x10
#define FE_INEXACT    0x20
#define FE_ALL_EXCEPT (FE_INVALID | FE_DIVBYZERO | FE_OVERFLOW | FE_UNDERFLOW | FE_INEXACT)

#define FE_TONEAREST  0x000
#define FE_DOWNWARD   0x400
#define FE_UPWARD     0x800
#define FE_TOWARDZERO 0xC00

typedef unsigned short fexcept_t;

/* fnstenv's 28 bytes, then MXCSR (WE programs). */
typedef struct {
    unsigned short control, reserved1, status, reserved2, tag, reserved3;
    unsigned int ip;
    unsigned short cs, opcode;
    unsigned int dp;
    unsigned short ds, reserved4;
    unsigned int mxcsr;
} fenv_t;

/* The environment a program starts with. */
#define FE_DFL_ENV ((const fenv_t *)-1)

int feclearexcept(int excepts);
int fegetexceptflag(fexcept_t *flagp, int excepts);
int feraiseexcept(int excepts);
int fesetexceptflag(const fexcept_t *flagp, int excepts);
int fetestexcept(int excepts);
int fegetround(void);
int fesetround(int round);
int fegetenv(fenv_t *envp);
int feholdexcept(fenv_t *envp);
int fesetenv(const fenv_t *envp);
int feupdateenv(const fenv_t *envp);

#ifdef __cplusplus
}
#endif

#endif
