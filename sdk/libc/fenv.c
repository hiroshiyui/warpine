/* SPDX-License-Identifier: GPL-3.0-or-later */
/* fenv.c - Warpine's small C runtime (ADR-0100 addendum 2026-12-11 (3)):
 * <fenv.h> on the x87's control and status words, and on SSE's MXCSR in
 * WE programs (32-bit SDK code uses the x87 only). */
#include <fenv.h>

#define FPU_RC_MASK      0x0C00
#define DEFAULT_CONTROL  0x037F    /* all exceptions masked, extended precision, to nearest */
#define DEFAULT_MXCSR    0x1F80    /* all exceptions masked, to nearest */
#define MXCSR_RC_SHIFT   3         /* MXCSR's rounding bits sit 3 above the x87's */

#if defined(__x86_64__) || defined(__SSE__)
#  define HAVE_MXCSR 1
static unsigned int get_mxcsr(void) { unsigned int m; __asm__ volatile("stmxcsr %0" : "=m"(m)); return m; }
static void set_mxcsr(unsigned int m) { __asm__ volatile("ldmxcsr %0" : : "m"(m)); }
#else
#  define HAVE_MXCSR 0
static unsigned int get_mxcsr(void) { return 0; }
static void set_mxcsr(unsigned int m) { (void)m; }
#endif

/* fnstenv masks every exception after it stores: fldenv puts it back. */
static void get_x87(fenv_t *e) { __asm__ volatile("fnstenv %0\n\tfldenv %0" : "=m"(*e)); }
static void set_x87(const fenv_t *e) { __asm__ volatile("fldenv %0" : : "m"(*e)); }

int feclearexcept(int excepts)
{
    fenv_t e;
    excepts &= FE_ALL_EXCEPT;
    get_x87(&e);
    e.status &= (unsigned short)~excepts;
    set_x87(&e);
    if (HAVE_MXCSR) set_mxcsr(get_mxcsr() & ~(unsigned int)excepts);
    return 0;
}

int fetestexcept(int excepts)
{
    unsigned short sw;
    __asm__ volatile("fnstsw %0" : "=am"(sw));
    return (int)((sw | get_mxcsr()) & (unsigned int)excepts & FE_ALL_EXCEPT);
}

/* The flags set as the operations would set them (the exceptions are
 * masked, so nothing traps). */
int feraiseexcept(int excepts)
{
    fenv_t e;
    excepts &= FE_ALL_EXCEPT;
    get_x87(&e);
    e.status |= (unsigned short)excepts;
    set_x87(&e);
    return 0;
}

int fegetexceptflag(fexcept_t *flagp, int excepts)
{
    *flagp = (fexcept_t)fetestexcept(excepts);
    return 0;
}

int fesetexceptflag(const fexcept_t *flagp, int excepts)
{
    feclearexcept(excepts);
    return feraiseexcept(*flagp & excepts);
}

int fegetround(void)
{
    unsigned short cw;
    __asm__ volatile("fnstcw %0" : "=m"(cw));
    return cw & FPU_RC_MASK;
}

int fesetround(int round)
{
    if (round & ~FPU_RC_MASK) return 1;
    unsigned short cw;
    __asm__ volatile("fnstcw %0" : "=m"(cw));
    cw = (unsigned short)((cw & ~FPU_RC_MASK) | round);
    __asm__ volatile("fldcw %0" : : "m"(cw));
    if (HAVE_MXCSR)
        set_mxcsr((get_mxcsr() & ~((unsigned int)FPU_RC_MASK << MXCSR_RC_SHIFT)) | ((unsigned int)round << MXCSR_RC_SHIFT));
    return 0;
}

int fegetenv(fenv_t *envp)
{
    get_x87(envp);
    envp->mxcsr = get_mxcsr();
    return 0;
}

int fesetenv(const fenv_t *envp)
{
    fenv_t e;
    if (envp == FE_DFL_ENV) {
        get_x87(&e);
        e.control = DEFAULT_CONTROL;
        e.status = 0;
        set_x87(&e);
        if (HAVE_MXCSR) set_mxcsr(DEFAULT_MXCSR);
        return 0;
    }
    set_x87(envp);
    if (HAVE_MXCSR) set_mxcsr(envp->mxcsr);
    return 0;
}

/* Save the environment, clear the flags; the exceptions stay masked (they
 * are by default, and nothing here unmasks them). */
int feholdexcept(fenv_t *envp)
{
    fegetenv(envp);
    feclearexcept(FE_ALL_EXCEPT);
    return 0;
}

int feupdateenv(const fenv_t *envp)
{
    int raised = fetestexcept(FE_ALL_EXCEPT);
    fesetenv(envp);
    return feraiseexcept(raised);
}
