/* SPDX-License-Identifier: GPL-3.0-or-later */
/* eglext.h - the constants of the EGL extensions Warpine has (ADR-0217):
 * EGL_KHR_create_context and EGL_KHR_gl_colorspace, in EGL 1.5 under names
 * without KHR. */
#ifndef __eglext_h_
#define __eglext_h_

#include <EGL/egl.h>

#define EGL_CONTEXT_MAJOR_VERSION_KHR 0x3098
#define EGL_CONTEXT_MINOR_VERSION_KHR 0x30FB
#define EGL_CONTEXT_FLAGS_KHR 0x30FC
#define EGL_CONTEXT_OPENGL_DEBUG_BIT_KHR 0x00000001
#define EGL_CONTEXT_OPENGL_ROBUST_ACCESS_BIT_KHR 0x00000004
#define EGL_CONTEXT_OPENGL_RESET_NOTIFICATION_STRATEGY_KHR 0x31BD
#define EGL_NO_RESET_NOTIFICATION_KHR 0x31BE
#define EGL_LOSE_CONTEXT_ON_RESET_KHR 0x31BF
#define EGL_OPENGL_ES3_BIT_KHR 0x00000040
#define EGL_GL_COLORSPACE_KHR 0x309D
#define EGL_GL_COLORSPACE_SRGB_KHR 0x3089
#define EGL_GL_COLORSPACE_LINEAR_KHR 0x308A

#endif /* __eglext_h_ */
