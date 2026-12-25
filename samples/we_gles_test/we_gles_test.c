/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_gles_test - OpenGL ES through EGL (ADR-0217): EGL's configurations,
 * contexts and surfaces, OpenGL ES 2.0's drawing from the program's memory
 * and from buffers, and what 3.0, 3.1 and 3.2 add, read back pel by pel. In
 * the end a triangle turns in a PM window and comes to rest, until the
 * window is closed. `we_gles_test lost` waits until its graphics process is
 * gone, and goes on with another. */

#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl32.h>
#include <GLES2/gl2ext.h>

#define SIZE 64
#define WIDTH 320
#define HEIGHT 240

static int failures;
static HAB hab;
static HWND frame, client;
static EGLDisplay display;
static EGLConfig config;
static EGLContext context;
static EGLSurface small, window;

static int check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) failures++;
    return ok;
}

static int error_is(GLenum wanted)
{
    GLenum e = glGetError();
    if (e != wanted) printf("     error %#x, not %#x\n", e, wanted);
    return e == wanted && glGetError() == GL_NO_ERROR;
}

/* The pel at x, y as 0xRRGGBB. */
static unsigned pel(int x, int y)
{
    GLubyte p[4] = { 1, 2, 3, 4 };
    glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p);
    return (unsigned)p[0] << 16 | (unsigned)p[1] << 8 | p[2];
}

static GLuint shader(GLenum type, const char *text)
{
    const GLchar *parts[2];
    GLint lengths[2], ok = 0;
    GLuint s = glCreateShader(type);
    /* In two pieces: the first by its length, the second by its zero. */
    parts[0] = text;
    parts[1] = text + 20;
    lengths[0] = 20;
    lengths[1] = -1;
    glShaderSource(s, 2, parts, lengths);
    glCompileShader(s);
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[400] = "";
        glGetShaderInfoLog(s, sizeof log, NULL, log);
        printf("     %s\n", log);
    }
    return s;
}

static GLuint program(const char *vertex, const char *fragment)
{
    GLint ok = 0;
    GLuint p = glCreateProgram(), v = shader(GL_VERTEX_SHADER, vertex), f = shader(GL_FRAGMENT_SHADER, fragment);
    glAttachShader(p, v);
    glAttachShader(p, f);
    glBindAttribLocation(p, 0, "at");
    glBindAttribLocation(p, 1, "color");
    glLinkProgram(p);
    glDeleteShader(v);
    glDeleteShader(f);
    glGetProgramiv(p, GL_LINK_STATUS, &ok);
    if (!ok) check("a program is linked", 0);
    return p;
}

/* EGL's display and configurations. 0 when there is no OpenGL ES. */
static int start(void)
{
    static const EGLint wanted[] = { EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
                                     EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_DEPTH_SIZE, 16, EGL_SAMPLES, 0, EGL_NONE };
    static const EGLint pixmaps[] = { EGL_SURFACE_TYPE, EGL_PIXMAP_BIT, EGL_NONE };
    static const EGLint wrong[] = { 0x1234, 5, EGL_NONE };
    EGLint major = 0, minor = 0, n = -1, all = 0, v = 0;
    EGLConfig some[2] = { NULL, NULL };

    display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    check("there is a display", display != EGL_NO_DISPLAY && eglGetError() == EGL_SUCCESS);
    check("it is not open yet", !eglGetConfigs(display, NULL, 0, &n) && eglGetError() == EGL_NOT_INITIALIZED && eglGetError() == EGL_SUCCESS);
    check("EGL tells its version without it", strncmp(eglQueryString(EGL_NO_DISPLAY, EGL_VERSION), "1.5", 3) == 0);
    if (!eglInitialize(display, &major, &minor)) return 0;
    check("EGL 1.5", major == 1 && minor == 5);
    check("its extensions", strstr(eglQueryString(display, EGL_EXTENSIONS), "EGL_KHR_surfaceless_context") != NULL);
    check("OpenGL ES is its only API", strcmp(eglQueryString(display, EGL_CLIENT_APIS), "OpenGL_ES") == 0 && eglBindAPI(EGL_OPENGL_ES_API) && !eglBindAPI(EGL_OPENVG_API)
          && eglGetError() == EGL_BAD_PARAMETER && eglQueryAPI() == EGL_OPENGL_ES_API);
    check("there are configurations", eglGetConfigs(display, NULL, 0, &all) && all > 0 && eglGetConfigs(display, some, 1, &n) && n == 1 && some[0] != NULL && some[1] == NULL);
    check("none for pixmaps", eglChooseConfig(display, pixmaps, some, 2, &n) && n == 0);
    check("a wrong attribute is refused", !eglChooseConfig(display, wrong, some, 2, &n) && eglGetError() == EGL_BAD_ATTRIBUTE);
    if (!check("a configuration fits", eglChooseConfig(display, wanted, &config, 1, &n) && n == 1)) return 0;
    check("it has what was asked for", eglGetConfigAttrib(display, config, EGL_DEPTH_SIZE, &v) && v >= 16 && eglGetConfigAttrib(display, config, EGL_BUFFER_SIZE, &v) && v >= 24
          && eglGetConfigAttrib(display, config, EGL_SURFACE_TYPE, &v) && (v & EGL_WINDOW_BIT));
    check("its functions are found by name", eglGetProcAddress("glClear") == (__eglMustCastToProperFunctionPointerType)glClear && eglGetProcAddress("glBegin") == NULL);
    return 1;
}

static void contexts(void)
{
    static const EGLint two[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
    static const EGLint nine[] = { EGL_CONTEXT_CLIENT_VERSION, 9, EGL_NONE };
    static const EGLint size[] = { EGL_WIDTH, SIZE, EGL_HEIGHT, SIZE, EGL_NONE };
    EGLint v = 0, w = 0;

    check("there is no version 9", eglCreateContext(display, config, EGL_NO_CONTEXT, nine) == EGL_NO_CONTEXT && eglGetError() == EGL_BAD_MATCH);
    check("no context shares with none", eglCreateContext(display, config, (EGLContext)77, two) == EGL_NO_CONTEXT && eglGetError() == EGL_BAD_CONTEXT);
    context = eglCreateContext(display, config, EGL_NO_CONTEXT, two);
    check("a context", context != EGL_NO_CONTEXT);
    small = eglCreatePbufferSurface(display, config, size);
    check("a surface without a window", small != EGL_NO_SURFACE && eglQuerySurface(display, small, EGL_WIDTH, &v) && v == SIZE);
    check("no pixmaps", eglCreatePixmapSurface(display, config, NULL, NULL) == EGL_NO_SURFACE && eglGetError() == EGL_BAD_NATIVE_PIXMAP);
    check("no window, no surface", eglCreateWindowSurface(display, config, 0x7FFFFFFF, NULL) == EGL_NO_SURFACE && eglGetError() == EGL_BAD_NATIVE_WINDOW);
    check("nothing is current yet", eglGetCurrentContext() == EGL_NO_CONTEXT && glGetString(GL_VERSION) == NULL && glGetError() == 0);
    check("a context with half its surfaces is refused", !eglMakeCurrent(display, small, EGL_NO_SURFACE, context) && eglGetError() == EGL_BAD_MATCH);
    check("the context is current", eglMakeCurrent(display, small, small, context) && eglGetError() == EGL_SUCCESS);
    check("EGL tells which", eglGetCurrentContext() == context && eglGetCurrentSurface(EGL_DRAW) == small && eglGetCurrentDisplay() == display);
    check("it knows its version", eglQueryContext(display, context, EGL_CONTEXT_CLIENT_VERSION, &v) && v == 2 && eglQueryContext(display, context, EGL_RENDER_BUFFER, &w) && w == EGL_BACK_BUFFER);
}

static const char VERTEX_2[] = "attribute vec4 at;   attribute vec4 color; varying vec4 c; uniform mat2 turn; void main() { c = color; gl_Position = vec4(turn * at.xy, at.zw); }";
static const char FRAGMENT_2[] = "precision mediump float; varying vec4 c; uniform sampler2D picture; uniform float mixed; void main() { gl_FragColor = mix(c, texture2D(picture, c.xy), mixed); }";

/* Two triangles over the whole surface: x, y, and a colour each. */
static const struct vertex { GLshort x, y; GLubyte color[4]; } corners[] = {
    { 0, 0, { 9, 9, 9, 9 } }, { -1, -1, { 0, 255, 0, 255 } }, { 1, -1, { 0, 255, 0, 255 } }, { 1, 1, { 0, 255, 0, 255 } }, { -1, 1, { 0, 255, 0, 255 } }
};

static GLuint plain;

static void clear(void)
{
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
}

/* OpenGL ES 2.0. */
static void version_2(void)
{
    static const GLfloat same[] = { 1, 0, 0, 1 };
    static const GLushort order[] = { 1, 2, 3, 1, 3, 4 };
    static const GLubyte bytes[] = { 0, 1, 2, 0, 2, 3 };
    static const GLubyte pels[] = { 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0 };
    GLint v[4] = { -1, -1, -1, -1 }, n = 0, at = -1;
    GLfloat m[4] = { 9, 9, 9, 9 };
    GLuint buffers[2] = { 0, 0 }, texture = 0;
    GLenum type = 0;
    GLvoid *pointer = NULL;
    char name[20] = "";
    const char *version = (const char *)glGetString(GL_VERSION);
    GLubyte row[4 * 3 + 2];

    check("OpenGL ES tells its version", version != NULL && strncmp(version, "OpenGL ES ", 10) == 0);
    glGetIntegerv(GL_VIEWPORT, v);
    check("the viewport is the surface", v[0] == 0 && v[1] == 0 && v[2] == SIZE && v[3] == SIZE);
    glEnable(0x1234);
    check("a wrong name is an error", error_is(GL_INVALID_ENUM));
    glClearColor(1, 1, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    check("the surface is cleared", pel(3, 3) == 0xFFFF00);

    plain = program(VERTEX_2, FRAGMENT_2);
    glUseProgram(plain);
    glGetProgramiv(plain, GL_ACTIVE_UNIFORMS, &n);
    glGetActiveAttrib(plain, 0, sizeof name, NULL, v, &type, name);
    check("a program tells its parts", n == 3 && (strcmp(name, "at") == 0 || strcmp(name, "color") == 0) && type == GL_FLOAT_VEC4 && glGetAttribLocation(plain, "color") == 1
          && glGetAttribLocation(plain, "none") == -1);
    at = glGetUniformLocation(plain, "turn");
    glUniformMatrix2fv(at, 1, GL_FALSE, same);
    glGetUniformfv(plain, at, m);
    check("a uniform is read back", at >= 0 && memcmp(m, same, sizeof m) == 0);

    /* Arrays in the program's memory. */
    clear();
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], &corners[0].x);
    glVertexAttribPointer(1, 4, GL_UNSIGNED_BYTE, GL_TRUE, sizeof corners[0], corners[0].color);
    glGetVertexAttribPointerv(1, GL_VERTEX_ATTRIB_ARRAY_POINTER, &pointer);
    glGetVertexAttribiv(1, GL_VERTEX_ATTRIB_ARRAY_STRIDE, &n);
    check("an array's place is told", pointer == corners[0].color && n == sizeof corners[0]);
    glDrawArrays(GL_TRIANGLE_FAN, 1, 4);
    check("arrays are drawn", pel(5, 5) == 0x00FF00 && pel(60, 60) == 0x00FF00);
    clear();
    glDrawElements(GL_TRIANGLES, 3, GL_UNSIGNED_SHORT, order);
    check("so are indices", pel(60, 5) == 0x00FF00 && pel(5, 60) == 0 && error_is(0));
    glGetVertexAttribiv(1, GL_VERTEX_ATTRIB_ARRAY_STRIDE, &n);
    check("the array is as it was", n == sizeof corners[0]);

    /* The indices in a buffer, the arrays not. */
    glGenBuffers(2, buffers);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, buffers[0]);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, sizeof order, order, GL_STATIC_DRAW);
    clear();
    glDrawElements(GL_TRIANGLES, 3, GL_UNSIGNED_SHORT, (const void *)6);
    check("indices from a buffer", pel(60, 5) == 0 && pel(5, 60) == 0x00FF00 && error_is(0));
    /* All in buffers. */
    glBindBuffer(GL_ARRAY_BUFFER, buffers[1]);
    glBufferData(GL_ARRAY_BUFFER, sizeof corners, NULL, GL_STATIC_DRAW);
    glBufferSubData(GL_ARRAY_BUFFER, 0, sizeof corners, corners);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], (const void *)0);
    glVertexAttribPointer(1, 4, GL_UNSIGNED_BYTE, GL_TRUE, sizeof corners[0], (const void *)4);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, 0);
    clear();
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_SHORT, order);
    check("arrays from a buffer", pel(5, 60) == 0x00FF00 && pel(60, 5) == 0x00FF00 && error_is(0));
    /* One in each. */
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], &corners[1].x);
    glBindBuffer(GL_ARRAY_BUFFER, buffers[1]);
    glVertexAttribPointer(1, 4, GL_UNSIGNED_BYTE, GL_TRUE, sizeof corners[0], (const void *)(4 + sizeof corners[0]));
    clear();
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_BYTE, bytes);
    check("one array in each", pel(5, 60) == 0x00FF00 && error_is(0));
    /* An array whose buffer is gone has no address. */
    glDeleteBuffers(2, buffers);
    clear();
    glDrawArrays(GL_TRIANGLES, 0, 3);
    check("an array of a buffer that is gone", error_is(0) && pel(5, 5) == 0);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], (const void *)0x10);
    glDisableVertexAttribArray(1);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    check("an array that is no memory", error_is(0) && pel(5, 5) == 0);
    /* One that no shader uses may be on, whatever it was. */
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], &corners[1].x);
    glEnableVertexAttribArray(1);
    glEnableVertexAttribArray(2);
    glEnableVertexAttribArray(3);
    glVertexAttribPointer(1, 4, GL_UNSIGNED_BYTE, GL_TRUE, sizeof corners[0], corners[1].color);
    glVertexAttribPointer(2, 2, GL_FLOAT, GL_FALSE, 0, (const void *)0x40);
    clear();
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_BYTE, bytes);
    check("arrays nobody uses", error_is(0) && pel(5, 60) == 0x00FF00);
    glDisableVertexAttribArray(1);
    glDisableVertexAttribArray(2);
    glDisableVertexAttribArray(3);

    /* A picture whose rows are aligned to 8. */
    glGenTextures(1, &texture);
    glBindTexture(GL_TEXTURE_2D, texture);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 8);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGB, 2, 2, 0, GL_RGB, GL_UNSIGNED_BYTE, pels);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glUniform1f(glGetUniformLocation(plain, "mixed"), 1);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], &corners[1].x);
    glVertexAttrib4f(1, 0.75f, 0.25f, 0, 1);
    glDrawArrays(GL_TRIANGLE_FAN, 0, 4);
    check("a texture's lower row", pel(9, 9) == 0x0000FF && error_is(0));
    glVertexAttrib4f(1, 0.25f, 0.75f, 0, 1);
    glDrawArrays(GL_TRIANGLE_FAN, 0, 4);
    check("and its upper one", pel(9, 9) == 0xFF00FF);
    glUniform1f(glGetUniformLocation(plain, "mixed"), 0);

    memset(row, 7, sizeof row);
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    glReadPixels(0, 0, 3, 1, GL_RGBA, GL_UNSIGNED_BYTE, row + 1);
    glPixelStorei(GL_PACK_ALIGNMENT, 4);
    check("pels are read, and no more", row[0] == 7 && row[1] == 255 && row[12] == 255 && row[13] == 7);
    /* Each direction has its own alignment: rows of 4 bytes are 8 apart. */
    memset(row, 7, sizeof row);
    glPixelStorei(GL_PACK_ALIGNMENT, 8);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glReadPixels(0, 0, 1, 2, GL_RGBA, GL_UNSIGNED_BYTE, row);
    check("read by the one that is for reading", error_is(0) && row[0] == 255 && row[4] == 7 && row[8] == 255 && row[12] == 7);
    glPixelStorei(GL_PACK_ALIGNMENT, 4);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    memset(row, 7, sizeof row);
    glPixelStorei(0x93A4, 1);
    check("no states but OpenGL ES' own", error_is(GL_INVALID_ENUM));
    glReadPixels(0, 0, 3, 1, 0x1234, GL_UNSIGNED_BYTE, row);
    check("a wrong format is refused", error_is(GL_INVALID_ENUM) && row[0] == 7);
    glDeleteTextures(1, &texture);
}

static const char VERTEX_3[] = "#version 300 es\n    layout(location=0) in vec2 at; layout(location=1) in vec2 step; layout(location=2) in ivec4 color; flat out ivec4 c; out vec2 seen;\n"
    "layout(std140) uniform Scale { vec4 scale; };\nvoid main() { c = color; seen = at * 2.0; gl_Position = vec4(at * scale.xy + step, 0, 1); }";
static const char FRAGMENT_3[] = "#version 300 es\n    precision highp float; flat in ivec4 c; in vec2 seen; out vec4 color; void main() { color = vec4(c) / 255.0 + vec4(seen, 0, 0) * 0.0; }";

/* A block of more uniforms than fit a small answer. */
static void large_block(void)
{
    enum { MEMBERS = 1100 };
    static GLint indices[MEMBERS + 1];
    char *text = malloc(MEMBERS * 20 + 200), *at = text;
    GLint n = 0, i, all = 1, four[4] = { 9, 9, 9, 9 };
    GLuint p = glCreateProgram(), v, f = shader(GL_FRAGMENT_SHADER, "#version 300 es\nprecision mediump float; out vec4 c; void main() { c = vec4(1); }");

    if (!text) return;
    at += sprintf(at, "#version 300 es\nlayout(std140) uniform Big {\n");
    for (i = 0; i < MEMBERS; i++) at += sprintf(at, "float m%d;\n", (int)i);
    sprintf(at, "};\nvoid main() { gl_Position = vec4(m0, m1, m2, m1099); }");
    v = shader(GL_VERTEX_SHADER, text);
    glAttachShader(p, v);
    glAttachShader(p, f);
    glLinkProgram(p);
    glGetActiveUniformBlockiv(p, 0, GL_UNIFORM_BLOCK_ACTIVE_UNIFORMS, &n);
    indices[MEMBERS] = 77;
    if (n == MEMBERS) glGetActiveUniformBlockiv(p, 0, GL_UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES, indices);
    for (i = 1; i < MEMBERS; i++) all &= indices[i] != indices[i - 1] && indices[i] >= 0 && indices[i] < MEMBERS;
    check("a block of 1100 uniforms", n == MEMBERS && all && indices[MEMBERS] == 77 && error_is(0));
    glDeleteProgram(p);
    glDeleteShader(v);
    glDeleteShader(f);
    free(text);

    glVertexAttribI4i(5, 1, 2, 3, 4);
    glGetVertexAttribIiv(5, GL_CURRENT_VERTEX_ATTRIB, four);
    check("an attribute's four values", four[0] == 1 && four[1] == 2 && four[2] == 3 && four[3] == 4);
    glGetIntegerv(GL_NUM_PROGRAM_BINARY_FORMATS, &n);
    glProgramBinary(p, 1, four, sizeof four);
    check("no programs but from their source", n == 0 && error_is(GL_INVALID_ENUM));
}

/* OpenGL ES 3.0. */
static void version_3(void)
{
    static const GLfloat quad[] = { -1, -1, 1, -1, -1, 1, 1, 1 };
    static const GLfloat steps[] = { -0.5f, 0, 0.5f, 0 };
    static const GLint colors[] = { 255, 0, 0, 255, 0, 0, 255, 255 };
    static const GLfloat scale[] = { 0.25f, 0.25f, 0, 0 };
    static const GLubyte strip[] = { 0, 1, 2, 255, 1, 3, 2 };
    static const GLenum attachment[] = { GL_COLOR_ATTACHMENT0 };
    static const char *const feedback[] = { "seen", "gl_Position" };
    static const char *const uniforms[] = { "scale", "none" };
    GLuint array = 0, b[4], frames[2], render[2], texture = 0, p, query = 0, done = 0, index[2] = { 7, 7 }, v, f;
    GLint n = 0, i, ok = 0;
    GLint64 most = 0;
    GLfloat *mapped, seen[24];
    const GLfloat *back;
    GLubyte *bytes, wide[4 * 4 * 4];
    void *pointer = NULL;
    GLsync sync;
    GLenum how;

    glGetIntegerv(GL_NUM_EXTENSIONS, &n);
    for (i = 0; i < n; i++) if (glGetStringi(GL_EXTENSIONS, i) == NULL || strstr((const char *)glGetString(GL_EXTENSIONS), (const char *)glGetStringi(GL_EXTENSIONS, i)) == NULL) ok = 1;
    check("the extensions one by one", ok == 0 && glGetStringi(GL_EXTENSIONS, n) == NULL && error_is(GL_INVALID_VALUE));
    glGetInteger64v(GL_MAX_ELEMENT_INDEX, &most);
    check("a value of 64 bits", most >= 0xFFFFFF);

    /* A program that also gives back what it computed. */
    p = glCreateProgram();
    v = shader(GL_VERTEX_SHADER, VERTEX_3);
    f = shader(GL_FRAGMENT_SHADER, FRAGMENT_3);
    glAttachShader(p, v);
    glAttachShader(p, f);
    glTransformFeedbackVaryings(p, 2, feedback, GL_INTERLEAVED_ATTRIBS);
    glLinkProgram(p);
    glGetProgramiv(p, GL_LINK_STATUS, &ok);
    glGetUniformIndices(p, 2, uniforms, index);
    check("a program with feedback", ok && index[0] != GL_INVALID_INDEX && index[1] == GL_INVALID_INDEX);
    glUseProgram(p);

    glGenVertexArrays(1, &array);
    glBindVertexArray(array);
    glGenBuffers(4, b);
    glBindBuffer(GL_ARRAY_BUFFER, b[0]);
    glBufferData(GL_ARRAY_BUFFER, sizeof quad + sizeof steps + sizeof colors, NULL, GL_STATIC_DRAW);
    mapped = glMapBufferRange(GL_ARRAY_BUFFER, 0, sizeof quad, GL_MAP_WRITE_BIT | GL_MAP_INVALIDATE_RANGE_BIT);
    if (check("a buffer is mapped", mapped != NULL)) memcpy(mapped, quad, sizeof quad);
    glGetBufferPointerv(GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, &pointer);
    check("and tells where", pointer == mapped);
    check("and unmapped", glUnmapBuffer(GL_ARRAY_BUFFER) == GL_TRUE);
    /* Only what is flushed is written. */
    bytes = glMapBufferRange(GL_ARRAY_BUFFER, sizeof quad, sizeof steps + sizeof colors, GL_MAP_WRITE_BIT | GL_MAP_FLUSH_EXPLICIT_BIT);
    if (check("a part of it is mapped", bytes != NULL)) {
        memcpy(bytes, steps, sizeof steps);
        memcpy(bytes + sizeof steps, colors, sizeof colors);
        glFlushMappedBufferRange(GL_ARRAY_BUFFER, 0, sizeof steps);
        glFlushMappedBufferRange(GL_ARRAY_BUFFER, sizeof steps, sizeof colors);
        glFlushMappedBufferRange(GL_ARRAY_BUFFER, sizeof steps, 4096);
        check("no more than that is flushed", error_is(GL_INVALID_VALUE));
        glUnmapBuffer(GL_ARRAY_BUFFER);
    }
    /* Flushed is more than what was written: the rest stays. */
    bytes = glMapBufferRange(GL_ARRAY_BUFFER, 0, sizeof quad, GL_MAP_WRITE_BIT | GL_MAP_FLUSH_EXPLICIT_BIT);
    if (bytes != NULL) ((GLfloat *)bytes)[0] = quad[0];
    glFlushMappedBufferRange(GL_ARRAY_BUFFER, 0, sizeof quad);
    glUnmapBuffer(GL_ARRAY_BUFFER);
    /* Written in one place, the rest stays. */
    bytes = glMapBufferRange(GL_ARRAY_BUFFER, 0, sizeof quad, GL_MAP_WRITE_BIT);
    if (bytes != NULL) ((GLfloat *)bytes)[1] = -1;
    glUnmapBuffer(GL_ARRAY_BUFFER);
    back = glMapBufferRange(GL_ARRAY_BUFFER, 0, sizeof quad + sizeof steps, GL_MAP_READ_BIT);
    check("it holds what was written", back != NULL && memcmp(back, quad, sizeof quad) == 0 && memcmp(back + 8, steps, sizeof steps) == 0);
    glUnmapBuffer(GL_ARRAY_BUFFER);
    check("twice is once too often", glUnmapBuffer(GL_ARRAY_BUFFER) == GL_FALSE && error_is(GL_INVALID_OPERATION));

    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (const void *)0);
    glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 0, (const void *)sizeof quad);
    glVertexAttribIPointer(2, 4, GL_INT, 0, (const void *)(sizeof quad + sizeof steps));
    for (i = 0; i < 3; i++) glEnableVertexAttribArray(i);
    glVertexAttribDivisor(1, 1);
    glVertexAttribDivisor(2, 1);
    glBindBuffer(GL_UNIFORM_BUFFER, b[1]);
    glBufferData(GL_UNIFORM_BUFFER, sizeof scale, scale, GL_STATIC_DRAW);
    glUniformBlockBinding(p, glGetUniformBlockIndex(p, "Scale"), 3);
    glBindBufferBase(GL_UNIFORM_BUFFER, 3, b[1]);
    clear();
    glGenQueries(1, &query);
    glBeginQuery(GL_ANY_SAMPLES_PASSED, query);
    glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, 2);
    glEndQuery(GL_ANY_SAMPLES_PASSED);
    check("instances are drawn", pel(16, 32) == 0xFF0000 && pel(48, 32) == 0x0000FF && pel(32, 32) == 0 && error_is(0));
    glGetQueryObjectuiv(query, GL_QUERY_RESULT, &done);
    check("and counted", done != 0);
    glEnable(GL_PRIMITIVE_RESTART_FIXED_INDEX);
    clear();
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, b[2]);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, sizeof strip, strip, GL_STATIC_DRAW);
    glDrawElementsInstanced(GL_TRIANGLE_STRIP, 7, GL_UNSIGNED_BYTE, 0, 2);
    check("a strip begins anew", pel(20, 36) == 0xFF0000 && pel(12, 28) == 0xFF0000 && error_is(0));
    glDisable(GL_PRIMITIVE_RESTART_FIXED_INDEX);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
    check("a vertex array has no arrays of the program's", glGetError() == GL_INVALID_OPERATION);
    glBindBuffer(GL_ARRAY_BUFFER, b[0]);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (const void *)0);

    /* What the vertices became. */
    glBindBuffer(GL_TRANSFORM_FEEDBACK_BUFFER, b[3]);
    glBufferData(GL_TRANSFORM_FEEDBACK_BUFFER, sizeof seen, NULL, GL_STREAM_READ);
    glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, 0, b[3]);
    glBeginTransformFeedback(GL_POINTS);
    glDrawArrays(GL_POINTS, 0, 4);
    glEndTransformFeedback();
    back = glMapBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER, 0, sizeof seen, GL_MAP_READ_BIT);
    check("the feedback", back != NULL && back[0] == -2 && back[1] == -2 && back[2] == -0.75f && back[6] == 2 && error_is(0));
    glUnmapBuffer(GL_TRANSFORM_FEEDBACK_BUFFER);

    sync = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
    how = glClientWaitSync(sync, GL_SYNC_FLUSH_COMMANDS_BIT, 5000000000ull);
    glGetSynciv(sync, GL_SYNC_STATUS, 1, NULL, &n);
    check("a fence is reached", glIsSync(sync) && (how == GL_CONDITION_SATISFIED || how == GL_ALREADY_SIGNALED) && n == GL_SIGNALED);
    glDeleteSync(sync);
    check("and gone", !glIsSync(sync) && glClientWaitSync(sync, 0, 0) == GL_WAIT_FAILED && error_is(GL_INVALID_VALUE));

    /* Pels through buffers, and a part of a larger picture. */
    memset(wide, 0, sizeof wide);
    for (i = 0; i < 2; i++) memcpy(wide + 4 * (4 * 1 + 1 + i), "\0\377\377\377", 4);
    glGenTextures(1, &texture);
    glBindTexture(GL_TEXTURE_2D, texture);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, 2, 2);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 4);
    glPixelStorei(GL_UNPACK_SKIP_ROWS, 1);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS, 1);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 2, 2, GL_RGBA, GL_UNSIGNED_BYTE, wide);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    glPixelStorei(GL_UNPACK_SKIP_ROWS, 0);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS, 0);
    glGenFramebuffers(2, frames);
    glBindFramebuffer(GL_FRAMEBUFFER, frames[0]);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
    check("a picture's part", glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE && pel(1, 0) == 0x00FFFF && pel(1, 1) == 0);
    glBindBuffer(GL_PIXEL_PACK_BUFFER, b[3]);
    glReadPixels(0, 0, 2, 2, GL_RGBA, GL_UNSIGNED_BYTE, (void *)8);
    bytes = glMapBufferRange(GL_PIXEL_PACK_BUFFER, 8, 16, GL_MAP_READ_BIT);
    check("pels into a buffer", bytes != NULL && bytes[0] == 0 && bytes[1] == 255 && bytes[9] == 0 && error_is(0));
    glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
    glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);

    /* Four samples a pel, brought together. */
    glGenRenderbuffers(2, render);
    glBindRenderbuffer(GL_RENDERBUFFER, render[0]);
    glRenderbufferStorageMultisample(GL_RENDERBUFFER, 4, GL_RGBA8, SIZE, SIZE);
    glBindFramebuffer(GL_FRAMEBUFFER, frames[1]);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, render[0]);
    glClearBufferfv(GL_COLOR, 0, (const GLfloat[]){ 0, 0, 1, 1 });
    glBindRenderbuffer(GL_RENDERBUFFER, render[1]);
    glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, SIZE, SIZE);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, frames[0]);
    glFramebufferRenderbuffer(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, render[1]);
    clear();
    glBlitFramebuffer(0, 0, SIZE, SIZE, 0, 0, SIZE, SIZE, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    glInvalidateFramebuffer(GL_READ_FRAMEBUFFER, 1, attachment);
    glBindFramebuffer(GL_FRAMEBUFFER, frames[0]);
    check("samples are brought together", pel(30, 30) == 0x0000FF && error_is(0));

    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    glDeleteFramebuffers(2, frames);
    glDeleteRenderbuffers(2, render);
    glDeleteTextures(1, &texture);
    glDeleteBuffers(4, b);
    glDeleteVertexArrays(1, &array);
    glDeleteQueries(1, &query);
    glDeleteProgram(p);
    glDeleteShader(v);
    glDeleteShader(f);
    large_block();
}

/* OpenGL ES 3.1: computing, and draws whose arguments are in buffers. */
static void version_31(void)
{
    static const char COMPUTE[] = "#version 310 es\n    layout(local_size_x=4) in; layout(std430, binding=0) buffer B { uint v[]; };\nvoid main() { v[gl_GlobalInvocationID.x] = gl_GlobalInvocationID.x * 3u; }";
    static const char *const SEPARATE = "#version 310 es\nprecision mediump float; layout(location=0) out vec4 c; layout(location=2) uniform vec4 u; void main() { c = u; }";
    static const char *const CORNERS = "#version 310 es\nvoid main() { gl_Position = vec4(gl_VertexID == 1 ? 3 : -1, gl_VertexID == 2 ? 3 : -1, 0, 1); }";
    static const GLuint groups[] = { 2, 1, 1 }, arguments[] = { 3, 1, 0, 0 };
    GLuint p = glCreateProgram(), s = shader(GL_COMPUTE_SHADER, COMPUTE), b[2], stages[2], pipeline = 0, array = 0;
    const GLuint *v;
    GLint ok = 0, size[3] = { 0, 0, 0 };

    glAttachShader(p, s);
    glLinkProgram(p);
    glGetProgramiv(p, GL_LINK_STATUS, &ok);
    glGetProgramiv(p, GL_COMPUTE_WORK_GROUP_SIZE, size);
    check("a program that computes", ok && size[0] == 4 && size[1] == 1 && size[2] == 1);
    glUseProgram(p);
    glGenBuffers(2, b);
    glBindBufferBase(GL_SHADER_STORAGE_BUFFER, 0, b[0]);
    glBufferData(GL_SHADER_STORAGE_BUFFER, 32, NULL, GL_DYNAMIC_READ);
    glDispatchComputeIndirect(0);
    check("no buffer says how much", error_is(GL_INVALID_OPERATION));
    glBindBuffer(GL_DISPATCH_INDIRECT_BUFFER, b[1]);
    glBufferData(GL_DISPATCH_INDIRECT_BUFFER, sizeof groups, groups, GL_STATIC_DRAW);
    glDispatchComputeIndirect(0);
    glMemoryBarrier(GL_BUFFER_UPDATE_BARRIER_BIT);
    v = glMapBufferRange(GL_SHADER_STORAGE_BUFFER, 0, 32, GL_MAP_READ_BIT);
    check("it computed", v != NULL && v[0] == 0 && v[1] == 3 && v[7] == 21 && error_is(0));
    glUnmapBuffer(GL_SHADER_STORAGE_BUFFER);

    stages[0] = glCreateShaderProgramv(GL_VERTEX_SHADER, 1, &CORNERS);
    stages[1] = glCreateShaderProgramv(GL_FRAGMENT_SHADER, 1, &SEPARATE);
    glGenProgramPipelines(1, &pipeline);
    glUseProgramStages(pipeline, GL_VERTEX_SHADER_BIT, stages[0]);
    glUseProgramStages(pipeline, GL_FRAGMENT_SHADER_BIT, stages[1]);
    glUseProgram(0);
    glBindProgramPipeline(pipeline);
    glProgramUniform4f(stages[1], 2, 1, 0, 1, 1);
    glGenVertexArrays(1, &array);
    glBindVertexArray(array);
    glBindBuffer(GL_DRAW_INDIRECT_BUFFER, b[1]);
    glBufferData(GL_DRAW_INDIRECT_BUFFER, sizeof arguments, arguments, GL_STATIC_DRAW);
    clear();
    glDrawArraysIndirect(GL_TRIANGLES, 0);
    check("a draw by a buffer's arguments", pel(32, 32) == 0xFF00FF && error_is(0));
    glDrawElementsIndirect(GL_TRIANGLES, GL_UNSIGNED_SHORT, 0);
    check("one without its indices", error_is(GL_INVALID_OPERATION));
    glBindProgramPipeline(0);
    glDeleteProgramPipelines(1, &pipeline);
    glDeleteVertexArrays(1, &array);
    glDeleteBuffers(2, b);
    glDeleteProgram(stages[0]);
    glDeleteProgram(stages[1]);
    glDeleteProgram(p);
    glDeleteShader(s);
}

/* OpenGL ES 3.2: a base for the indices, labels, and pictures copied. */
static void version_32(void)
{
    static const GLubyte order[] = { 0, 1, 2 };
    static const GLfloat same[] = { 1, 0, 0, 1 };
    static const GLuint two = 0xFF00FFFFu;
    GLuint t[2], f = 0;
    GLsizei n = 0;
    char label[12] = "";

    glUseProgram(plain);
    glUniformMatrix2fv(glGetUniformLocation(plain, "turn"), 1, GL_FALSE, same);
    glVertexAttribPointer(0, 2, GL_SHORT, GL_FALSE, sizeof corners[0], &corners[0].x);
    glEnableVertexAttribArray(0);
    glVertexAttrib4f(1, 0, 1, 1, 1);
    clear();
    glDrawElementsBaseVertex(GL_TRIANGLES, 3, GL_UNSIGNED_BYTE, order, 1);
    check("indices from a base on", pel(60, 5) == 0x00FFFF && pel(5, 60) == 0 && error_is(0));
    glDrawElementsBaseVertex(GL_TRIANGLES, 3, GL_UNSIGNED_BYTE, order, -1);
    check("a base below the arrays", error_is(GL_INVALID_OPERATION));
    glDisableVertexAttribArray(0);

    glGenTextures(2, t);
    glBindTexture(GL_TEXTURE_2D, t[0]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, 1, 1);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, &two);
    glBindTexture(GL_TEXTURE_2D, t[1]);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, 4, 4);
    glCopyImageSubData(t[0], GL_TEXTURE_2D, 0, 0, 0, 0, t[1], GL_TEXTURE_2D, 0, 2, 3, 0, 1, 1, 1);
    glGenFramebuffers(1, &f);
    glBindFramebuffer(GL_FRAMEBUFFER, f);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t[1], 0);
    check("a pel is copied", pel(2, 3) == 0xFFFF00 && error_is(0));
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    glObjectLabel(GL_TEXTURE, t[0], -1, "a texture");
    glGetObjectLabel(GL_TEXTURE, t[0], sizeof label, &n, label);
    check("an object has a label", n == 9 && strcmp(label, "a texture") == 0 && error_is(0));
    glDeleteFramebuffers(1, &f);
    glDeleteTextures(2, t);
}

static EGLint thread_error;
static int thread_ok;

/* Another thread, with a context of its own that shares this one's objects. */
static void APIENTRY other_thread(ULONG_PTR texture)
{
    static const EGLint two[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
    EGLContext mine;
    eglMakeCurrent(display, small, small, context);
    thread_error = eglGetError();
    mine = eglCreateContext(display, config, context, two);
    thread_ok = eglGetCurrentContext() == EGL_NO_CONTEXT && eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, mine) && glIsTexture(texture) && !glIsEnabled(GL_BLEND);
    glEnable(GL_SCISSOR_TEST);
    eglDestroyContext(display, mine);
    thread_ok = thread_ok && eglGetCurrentContext() == mine && glIsEnabled(GL_SCISSOR_TEST);
}

static void threads(void)
{
    GLuint texture = 0;
    TID tid = 0;
    EGLSync sync;
    EGLAttrib v = 0;
    glGenTextures(1, &texture);
    glBindTexture(GL_TEXTURE_2D, texture);
    glEnable(GL_BLEND);
    if (DosCreateThread(&tid, other_thread, texture, 0, 65536) == 0) DosWaitThread(&tid, DCWW_WAIT);
    check("a context is one thread's", thread_error == EGL_BAD_ACCESS);
    check("a thread has its own, and shares the objects", thread_ok);
    check("this one's is as it was", glIsEnabled(GL_BLEND) && !glIsEnabled(GL_SCISSOR_TEST) && eglGetCurrentContext() == context);
    glDisable(GL_BLEND);
    glDeleteTextures(1, &texture);

    sync = eglCreateSync(display, EGL_SYNC_FENCE, NULL);
    check("EGL's fence", sync != EGL_NO_SYNC && eglClientWaitSync(display, sync, EGL_SYNC_FLUSH_COMMANDS_BIT, EGL_FOREVER) == EGL_CONDITION_SATISFIED
          && eglGetSyncAttrib(display, sync, EGL_SYNC_STATUS, &v) && v == EGL_SIGNALED && eglWaitSync(display, sync, 0));
    check("and its end", eglDestroySync(display, sync) && !eglDestroySync(display, sync) && eglGetError() == EGL_BAD_PARAMETER);
}

/* The triangle, turned by a part of a full turn, by the sine and cosine of
 * steps of a hundredth. */
static void scene(int step)
{
    static const GLfloat at[] = { 0, 0.8f, -0.7f, -0.5f, 0.7f, -0.5f };
    static const GLfloat color[] = { 1, 0.3f, 0.2f, 0.2f, 0.8f, 0.3f, 0.2f, 0.4f, 1 };
    const float s = 0.0627905f, c = 0.9980267f;
    GLfloat turn[4] = { 1, 0, 0, 1 };
    EGLint w = 1, h = 1;
    int i;
    for (i = 0; i < step % 100; i++) {
        float x = turn[0] * c - turn[1] * s, y = turn[0] * s + turn[1] * c;
        turn[0] = x;
        turn[1] = y;
    }
    turn[2] = -turn[1];
    turn[3] = turn[0];
    eglQuerySurface(display, window, EGL_WIDTH, &w);
    eglQuerySurface(display, window, EGL_HEIGHT, &h);
    glViewport((w - (w < h ? w : h)) / 2, (h - (w < h ? w : h)) / 2, w < h ? w : h, w < h ? w : h);
    glClearColor(0.2f, 0.2f, 0.4f, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glUseProgram(plain);
    glUniform1f(glGetUniformLocation(plain, "mixed"), 0);
    glUniformMatrix2fv(glGetUniformLocation(plain, "turn"), 1, GL_FALSE, turn);
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, at);
    glVertexAttribPointer(1, 3, GL_FLOAT, GL_FALSE, 0, color);
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    glDrawArrays(GL_TRIANGLES, 0, 3);
}

static MRESULT EXPENTRY window_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) {
        RECTL r;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        WinEndPaint(hps);
        if (window != EGL_NO_SURFACE) {
            scene(10);
            eglSwapBuffers(display, window);
        }
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static void in_window(void)
{
    ULONG before, after;
    EGLint v = 0, w = 0;
    unsigned middle;
    int i, ok = 1;

    window = eglCreateWindowSurface(display, config, client, NULL);
    check("a window's surface", window != EGL_NO_SURFACE && eglQuerySurface(display, window, EGL_WIDTH, &w) && eglQuerySurface(display, window, EGL_HEIGHT, &v) && w == WIDTH && v == HEIGHT);
    check("a window has one", eglCreateWindowSurface(display, config, client, NULL) == EGL_NO_SURFACE && eglGetError() == EGL_BAD_ALLOC);
    check("only the current one is swapped", !eglSwapBuffers(display, window) && eglGetError() == EGL_BAD_SURFACE);
    check("it is current", eglMakeCurrent(display, window, window, context));
    eglSwapInterval(display, 0);
    scene(0);
    middle = pel(WIDTH / 2, HEIGHT / 2);
    check("the triangle is there", middle != 0x333366 && middle != 0 && pel(2, 2) == 0x333366 && error_is(0));
    WinSetWindowPos(frame, 0, 0, 0, 500, 400, SWP_SIZE);
    eglSwapBuffers(display, window);
    eglQuerySurface(display, window, EGL_WIDTH, &v);
    check("it follows its window", v > WIDTH);
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &before, sizeof before);
    for (i = 0; i < 60; i++) ok = ok && eglSwapBuffers(display, window);
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &after, sizeof after);
    check("with an interval of 0 nothing waits for the screen", ok && after - before < 900);
    eglSwapInterval(display, 1);
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &before, sizeof before);
    for (i = 1; i <= 110; i++) {
        scene(i);
        ok = ok && eglSwapBuffers(display, window);
    }
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &after, sizeof after);
    check("it turns, at the screen's pace", ok && after - before >= 300);
}

/* The graphics process ends: calls say so, and the next eglInitialize has
 * another. */
static void lose(void)
{
    int i;
    EGLint major;
    GLenum e = 0;
    printf("waiting to lose it\n");
    fflush(stdout);
    for (i = 0; i < 3000 && e == 0; i++) {
        DosSleep(10);
        glClear(GL_COLOR_BUFFER_BIT);
        e = glGetError();
    }
    check("the context is lost", e == GL_CONTEXT_LOST && glGetError() == 0 && glGetGraphicsResetStatus() != 0);
    check("EGL says so too", !eglSwapBuffers(display, window) && eglGetError() == EGL_CONTEXT_LOST);
    window = EGL_NO_SURFACE;
    check("the display opens again", eglInitialize(display, &major, NULL) && eglGetCurrentContext() == EGL_NO_CONTEXT);
    {
        static const EGLint two[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
        context = eglCreateContext(display, config, EGL_NO_CONTEXT, two);
        window = eglCreateWindowSurface(display, config, client, NULL);
    }
    check("a new context has a new process", context != EGL_NO_CONTEXT && eglMakeCurrent(display, window, window, context));
    plain = program(VERTEX_2, FRAGMENT_2);
    scene(10);
    check("and draws", eglSwapBuffers(display, window) && error_is(0));
}

int main(int argc, char **argv)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST;
    EGLint three[] = { EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 2, EGL_CONTEXT_OPENGL_ROBUST_ACCESS, EGL_TRUE, EGL_NONE };
    GLint major = 0, minor = 0;
    HMQ hmq;
    QMSG msg;
    RECTL r = { 0, 0, WIDTH, HEIGHT };

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, "EsClient", window_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, "EsClient", "OpenGL ES", 0, NULLHANDLE, 1, &client);
    WinCalcFrameRect(frame, &r, FALSE);
    WinSetWindowPos(frame, HWND_TOP, 40, 200, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);

    if (!start()) {
        printf("skip we_gles_test: no OpenGL ES here\n");
        goto close;
    }
    contexts();
    version_2();
    threads();
    /* A context of version 3.2 for the rest, or the newest there is. */
    {
        EGLContext old = context;
        while ((context = eglCreateContext(display, config, old, three)) == EGL_NO_CONTEXT && three[3] > 0) three[3]--;
        if (check("a context of version 3, sharing with the first", context != EGL_NO_CONTEXT && eglMakeCurrent(display, small, small, context))) {
            eglDestroyContext(display, old);
            glGetIntegerv(GL_MAJOR_VERSION, &major);
            glGetIntegerv(GL_MINOR_VERSION, &minor);
            check("it is of version 3", major == 3 && glGetGraphicsResetStatus() == GL_NO_ERROR);
            version_3();
            if (minor >= 1) version_31();
            if (minor >= 2) version_32();
        } else context = old;
    }
    in_window();
    if (argc > 1 && strcmp(argv[1], "lost") == 0) {
        lose();
        WinPostQueueMsg(hmq, WM_QUIT, 0, 0);
    }
    printf("we_gles_test: %s\n", failures ? "FAIL" : "all checks passed");
    fflush(stdout);
    WinInvalidateRect(client, NULL, TRUE);
close:
    while (WinGetMsg(hab, &msg, 0, 0, 0)) WinDispatchMsg(hab, &msg);
    if (window != EGL_NO_SURFACE) {
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        printf("we_gles_test: %s\n", eglTerminate(display) && !eglQueryString(display, EGL_VENDOR) ? "ended" : "FAIL");
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    printf("we_gles_test: closed\n");
    return failures != 0;
}
