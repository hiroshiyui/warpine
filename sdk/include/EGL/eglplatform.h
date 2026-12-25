/* SPDX-License-Identifier: GPL-3.0-or-later */
/* eglplatform.h - EGL's types in Warpine (ADR-0217). A native window is a PM
 * window's handle (HWND); there are no native pixmaps, and one display,
 * EGL_DEFAULT_DISPLAY. EGL is for WE programs only. */
#ifndef __eglplatform_h_
#define __eglplatform_h_

#ifndef __LP64__
#error "EGL is for WE programs (lx-link --we); 32-bit programs have GL/pgl.h"
#endif

#include <KHR/khrplatform.h>

#define EGLAPI
#define EGLAPIENTRY
#define EGLAPIENTRYP *

#ifdef __cplusplus
#define EGL_CAST(type, value) (static_cast<type>(value))
#else
#define EGL_CAST(type, value) ((type)(value))
#endif

typedef void *EGLNativeDisplayType;
typedef void *EGLNativePixmapType;
/* An HWND, as <os2.h> has it. */
typedef uint32_t EGLNativeWindowType;
typedef EGLNativeDisplayType NativeDisplayType;
typedef EGLNativePixmapType NativePixmapType;
typedef EGLNativeWindowType NativeWindowType;

typedef int32_t EGLint;
typedef unsigned int EGLBoolean;
typedef unsigned int EGLenum;
typedef intptr_t EGLAttrib;
typedef uint64_t EGLTime;
typedef void *EGLDisplay;
typedef void *EGLConfig;
typedef void *EGLSurface;
typedef void *EGLContext;
typedef void *EGLClientBuffer;
typedef void *EGLSync;
typedef void *EGLImage;
typedef void (*__eglMustCastToProperFunctionPointerType)(void);

#endif /* __eglplatform_h_ */
