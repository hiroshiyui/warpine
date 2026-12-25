/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pgl.h - OpenGL in PM windows (ADR-0217), by IBM's "OpenGL on OS/2 Warp".
 *
 * A context draws into a window once pglMakeCurrent has them together. A
 * process has one current context, for all its threads. What GPI and OpenGL
 * draw into one window, fonts and palettes are not there yet. */
#ifndef __PGL_H__
#define __PGL_H__

#ifndef INCL_WIN
#define INCL_WIN
#endif
#include <os2.h>
#include <GL/gl.h>

#ifdef __cplusplus
extern "C" {
#endif

#define PGL_None 0

/* pglChooseConfig's attributes; those marked = are followed by a value. */
#define PGL_USE_GL 1
#define PGL_BUFFER_SIZE 2       /* = */
#define PGL_LEVEL 3             /* = */
#define PGL_RGBA 4
#define PGL_DOUBLEBUFFER 5
#define PGL_STEREO 6
#define PGL_AUX_BUFFERS 7       /* = */
#define PGL_RED_SIZE 8          /* = */
#define PGL_GREEN_SIZE 9        /* = */
#define PGL_BLUE_SIZE 10        /* = */
#define PGL_ALPHA_SIZE 11       /* = */
#define PGL_DEPTH_SIZE 12       /* = */
#define PGL_STENCIL_SIZE 13     /* = */
#define PGL_ACCUM_RED_SIZE 14   /* = */
#define PGL_ACCUM_GREEN_SIZE 15 /* = */
#define PGL_ACCUM_BLUE_SIZE 16  /* = */
#define PGL_ACCUM_ALPHA_SIZE 17 /* = */
#define PGL_SINGLEBUFFER 18

typedef LHANDLE HGC;

typedef struct visualconfig {
    ULONG vid;
    BOOL rgba;
    int redSize, greenSize, blueSize, alphaSize;
    ULONG redMask, greenMask, blueMask;
    int accumRedSize, accumGreenSize, accumBlueSize, accumAlphaSize;
    BOOL doubleBuffer;
    BOOL stereo;
    int bufferSize;
    int depthSize;
    int stencilSize;
    int auxBuffers;
    int level;
    PVOID reserved;
    struct visualconfig *next;
} VISUALCONFIG, *PVISUALCONFIG;

PVISUALCONFIG APIENTRY pglChooseConfig(HAB hab, int *attriblist);
PVISUALCONFIG *APIENTRY pglQueryConfigs(HAB hab);
HGC APIENTRY pglCreateContext(HAB hab, PVISUALCONFIG pVisualConfig, HGC ShareList, BOOL IsDirect);
BOOL APIENTRY pglDestroyContext(HAB hab, HGC hgc);
BOOL APIENTRY pglMakeCurrent(HAB hab, HGC hgc, HWND hwnd);
HGC APIENTRY pglGetCurrentContext(HAB hab);
HWND APIENTRY pglGetCurrentWindow(HAB hab);
LONG APIENTRY pglIsIndirect(HAB hab, HGC hgc);
void APIENTRY pglSwapBuffers(HAB hab, HWND hwnd);
LONG APIENTRY pglQueryCapability(HAB hab);
void APIENTRY pglQueryVersion(HAB hab, int *major, int *minor);

#ifdef __cplusplus
}
#endif

#endif /* __PGL_H__ */
