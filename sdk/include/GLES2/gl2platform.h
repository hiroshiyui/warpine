/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gl2platform.h - what OpenGL ES' headers build on (ADR-0217): the types of
 * "OpenGL ES 3.2", table 2.2. OpenGL ES is for WE programs only. */
#ifndef __gl2platform_h_
#define __gl2platform_h_

#ifndef __LP64__
#error "OpenGL ES is for WE programs (lx-link --we); 32-bit programs have GL/gl.h"
#endif

#include <KHR/khrplatform.h>

#define GL_APICALL
#define GL_APIENTRY
#define GL_APIENTRYP *
/* What the linker calls a function: OpenGL has some of the same names, which
 * lx-link takes for OpenGL's (GL/gl.h) without the module's name. */
#define GL_LINK_NAME(name) __asm__("GLESV2." #name)

typedef void GLvoid;
typedef char GLchar;
typedef unsigned char GLboolean;
typedef int8_t GLbyte;
typedef uint8_t GLubyte;
typedef int16_t GLshort;
typedef uint16_t GLushort;
typedef uint16_t GLhalf;
typedef unsigned int GLenum;
typedef unsigned int GLbitfield;
typedef unsigned int GLuint;
typedef int GLint;
typedef int GLsizei;
typedef int32_t GLfixed;
typedef float GLfloat;
typedef float GLclampf;
typedef int64_t GLint64;
typedef uint64_t GLuint64;
typedef intptr_t GLintptr;
typedef intptr_t GLsizeiptr;
typedef struct __GLsync *GLsync;
typedef void (GL_APIENTRY *GLDEBUGPROC)(GLenum source, GLenum type, GLuint id, GLenum severity, GLsizei length, const GLchar *message, const void *userParam);

#endif /* __gl2platform_h_ */
