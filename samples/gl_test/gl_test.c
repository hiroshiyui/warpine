/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gl_test - OpenGL 1.1 in a PM window (ADR-0217): PGL's configurations and
 * contexts, what OpenGL draws, read back pel by pel, what it reads from and
 * writes to the program's memory, and GLU. In the end it draws a scene that
 * stays until the window is closed. `gl_test lost` waits until its graphics
 * process is gone, and goes on with another. samples/we_gl_test builds the same
 * source as a WE program. */

#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <GL/gl.h>
#include <GL/glu.h>
#include <GL/pgl.h>

#define WIDTH 320
#define HEIGHT 240
#define WRAP 0x812F /* GL_CLAMP_TO_EDGE */

static int failures;
static HAB hab;
static HWND frame, client;
static HGC context;

static int check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) failures++;
    return ok;
}

/* The pel at x, y of the buffer read from, as 0xRRGGBB. */
static ULONG pel(int x, int y)
{
    GLubyte p[4] = { 1, 2, 3, 4 };
    glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p);
    return (ULONG)p[0] << 16 | (ULONG)p[1] << 8 | p[2];
}

static int is_near(double a, double b) { return a - b < 0.001 && b - a < 0.001; }

static MRESULT EXPENTRY window_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) {
        RECTL r;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        WinEndPaint(hps);
        /* The front buffer is still there. */
        if (context != 0 && pglGetCurrentWindow(hab) == hwnd) {
            glDrawBuffer(GL_FRONT);
            glFlush();
            glDrawBuffer(GL_BACK);
        }
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* PGL's configurations and contexts. 0 when there is no OpenGL. */
static int start(void)
{
    int wanted[] = { PGL_RGBA, PGL_RED_SIZE, 4, PGL_GREEN_SIZE, 4, PGL_BLUE_SIZE, 4, PGL_DEPTH_SIZE, 16, PGL_STENCIL_SIZE, 0, PGL_DOUBLEBUFFER, 0 };
    int indexed[] = { PGL_DOUBLEBUFFER, 0 };
    int major = -1, minor = -1, n = 0;
    PVISUALCONFIG config, *all;

    if (pglQueryCapability(hab) == 0) return 0;
    pglQueryVersion(hab, &major, &minor);
    check("PGL has a version", major >= 1 && minor >= 0);
    all = pglQueryConfigs(hab);
    while (all != NULL && all[n] != NULL) n++;
    check("the configurations are a list", n >= 1 && all[0]->rgba && all[0]->next == all[1]);
    check("there is none of colour indices", pglChooseConfig(hab, indexed) == NULL);
    config = pglChooseConfig(hab, wanted);
    if (!check("a configuration fits", config != NULL)) return 0;
    check("it has what was asked for", config->rgba && config->doubleBuffer && config->redSize >= 4 && config->depthSize >= 16);
    context = pglCreateContext(hab, config, 0, TRUE);
    if (!check("a context", context != 0)) return 0;
    /* The book lets a program give them back. */
    free(config);
    check("a context without a configuration is refused", pglCreateContext(hab, (PVISUALCONFIG)wanted, 0, TRUE) == 0);
    check("no context is current", pglGetCurrentContext(hab) == 0 && glGetError() == 0 && glGetString(GL_VERSION) == NULL);
    check("a context without a window is refused", !pglMakeCurrent(hab, context, 0x7FFFFFFF));
    check("the context is current", pglMakeCurrent(hab, context, client));
    check("PGL tells which", pglGetCurrentContext(hab) == context && pglGetCurrentWindow(hab) == client && pglIsIndirect(hab, context) == 0);
    check("another is none", pglIsIndirect(hab, context + 7) < 0);
    return 1;
}

static void state(void)
{
    GLint v[4] = { -1, -1, -1, -1 }, unpack = 0, buffer = 0;
    GLfloat f = 0, color[4];
    GLdouble m[16];
    GLboolean b = 9;
    RECTL r;
    const char *version = (const char *)glGetString(GL_VERSION);

    check("OpenGL's version is 1.1", version != NULL && strncmp(version, "1.1", 3) == 0 && glGetString(GL_VERSION) == (const GLubyte *)version);
    WinQueryWindowRect(client, &r);
    glGetIntegerv(GL_VIEWPORT, v);
    check("the viewport is the window", v[0] == 0 && v[1] == 0 && v[2] == r.xRight && v[3] == r.yTop);
    glGetBooleanv(GL_DOUBLEBUFFER, &b);
    glGetIntegerv(GL_DRAW_BUFFER, &buffer);
    check("the back buffer is drawn into", b == GL_TRUE && buffer == GL_BACK);
    glGetIntegerv(GL_UNPACK_ALIGNMENT, &unpack);
    glGetFloatv(GL_PACK_ALIGNMENT, &f);
    check("rows are aligned to 4", unpack == 4 && f == 4.0f);
    glColor4f(0.25f, 0.5f, 0.75f, 1.0f);
    glGetFloatv(GL_CURRENT_COLOR, color);
    check("the colour is told", is_near(color[0], 0.25) && is_near(color[1], 0.5) && is_near(color[2], 0.75));

    glEnable(0x1234);
    check("a wrong name is an error", glGetError() == GL_INVALID_ENUM && glGetError() == GL_NO_ERROR);
    glPixelStorei(GL_PACK_ALIGNMENT, 3);
    check("so is a wrong alignment", glGetError() == GL_INVALID_VALUE && glGetError() == GL_NO_ERROR);
    check("GLU names it", strcmp((const char *)gluErrorString(GL_INVALID_VALUE), "invalid value") == 0);

    glMatrixMode(GL_PROJECTION);
    glLoadIdentity();
    gluPerspective(90.0, 1.0, 1.0, 3.0);
    glGetDoublev(GL_PROJECTION_MATRIX, m);
    check("gluPerspective's matrix", is_near(m[0], 1) && is_near(m[5], 1) && is_near(m[10], -2) && is_near(m[11], -1) && is_near(m[14], -3));
    glLoadIdentity();
    glOrtho(0, v[2], 0, v[3], -1, 1);
    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
}

static void drawing(void)
{
    static const GLfloat square[] = { 60, 20, 100, 20, 100, 60, 60, 60 };
    static const GLubyte colors[] = { 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 255 };
    static const GLubyte order[] = { 0, 1, 2, 0, 2, 3 };
    static const GLfloat mixed[] = { 0, 1, 1, 110, 20, 0, 0, 1, 1, 150, 20, 0, 0, 1, 1, 150, 60, 0, 0, 1, 1, 110, 60, 0 };
    static const GLfloat curve[2][5] = { { 200, 40, 0, 9, 9 }, { 240, 40, 0, 9, 9 } };
    static const GLubyte dots[] = { 0xF0, 0xF0, 0xF0, 0xF0 };
    GLuint list = glGenLists(1);
    GLvoid *at = NULL;

    glClearColor(1, 1, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    check("the buffer is cleared", pel(3, 3) == 0xFFFF00);

    glColor3f(1, 0, 0);
    glBegin(GL_TRIANGLES);
    glVertex2f(10, 10);
    glVertex2i(50, 10);
    glVertex3d(10, 50, 0);
    glEnd();
    check("a triangle", pel(15, 15) == 0xFF0000 && pel(48, 48) == 0xFFFF00);

    glEnableClientState(GL_VERTEX_ARRAY);
    glEnableClientState(GL_COLOR_ARRAY);
    glVertexPointer(2, GL_FLOAT, 0, square);
    glColorPointer(3, GL_UNSIGNED_BYTE, 0, colors);
    glGetPointerv(GL_VERTEX_ARRAY_POINTER, &at);
    check("an array is told", at == (GLvoid *)square && glIsEnabled(GL_VERTEX_ARRAY));
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_BYTE, order);
    check("a square by its elements", pel(65, 55) == 0x0000FF && pel(95, 25) == 0x0000FF);
    glInterleavedArrays(GL_C3F_V3F, 0, mixed);
    glDrawArrays(GL_QUADS, 0, 4);
    check("one of interleaved arrays", pel(130, 40) == 0x00FFFF);
    glTranslatef(0, 50, 0);
    glBegin(GL_POLYGON);
    glArrayElement(0);
    glArrayElement(1);
    glArrayElement(2);
    glArrayElement(3);
    glEnd();
    glLoadIdentity();
    check("one element after another", pel(130, 90) == 0x00FFFF && pel(130, 65) == 0xFFFF00);
    glDisableClientState(GL_VERTEX_ARRAY);
    glDisableClientState(GL_COLOR_ARRAY);

    glNewList(list, GL_COMPILE);
    glColor3ub(0, 255, 0);
    glRectf(160, 20, 190, 50);
    glEndList();
    check("a list draws nothing yet", pel(170, 30) == 0xFFFF00);
    glCallLists(1, GL_UNSIGNED_INT, &list);
    check("and then what it has", pel(170, 30) == 0x00FF00);

    /* A straight curve, whose points are 5 floats apart. */
    glMap1f(GL_MAP1_VERTEX_3, 0, 1, 5, 2, &curve[0][0]);
    glEnable(GL_MAP1_VERTEX_3);
    glColor3f(0, 0, 0);
    glLineWidth(5);
    glMapGrid1f(4, 0, 1);
    glEvalMesh1(GL_LINE, 0, 4);
    glLineWidth(1);
    check("an evaluator's line", pel(220, 40) == 0x000000 && pel(220, 50) == 0xFFFF00);
    {
        GLfloat points[6] = { 0, 0, 0, 0, 0, 0 };
        GLint least = 0;
        glGetMapfv(GL_MAP1_VERTEX_3, GL_COEFF, points);
        glGetMapiv(GL_MAP1_VERTEX_3, GL_ORDER, &least);
        check("and its points", points[0] == 200 && points[3] == 240 && points[4] == 40 && least == 2);
    }
    glDisable(GL_MAP1_VERTEX_3);

    glColor3f(1, 0, 1);
    glRasterPos2i(250, 20);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glBitmap(8, 4, 0, 0, 0, 0, dots);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    check("a bitmap", pel(251, 21) == 0xFF00FF && pel(256, 21) == 0xFFFF00);
    check("no error on the way", glGetError() == GL_NO_ERROR);
}

static void memory(void)
{
    static GLubyte wide[16 * 9 * 3], back[16 * 16 * 4];
    GLfloat depth = 9;
    GLuint names[2] = { 0, 0 }, hits[32];
    GLfloat fed[32];
    GLint n;
    int i, x, y, ok;

    /* A 4x4 picture within one of 9 pels a row, from its second pel and
     * third row on: rows of 27 bytes, 28 with their alignment. */
    memset(wide, 0x55, sizeof(wide));
    for (y = 0; y < 4; y++) for (x = 0; x < 4; x++) {
        GLubyte *p = &wide[(y + 2) * 28 + (x + 1) * 3];
        p[0] = (GLubyte)(x * 60);
        p[1] = (GLubyte)(y * 60);
        p[2] = 200;
    }
    glGenTextures(2, names);
    check("names of textures", names[0] != 0 && names[1] != 0 && names[0] != names[1]);
    glBindTexture(GL_TEXTURE_2D, names[0]);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 9);
    glPixelStorei(GL_UNPACK_SKIP_ROWS, 2);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS, 1);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGB, 4, 4, 0, GL_RGB, GL_UNSIGNED_BYTE, wide);
    glPushClientAttrib(GL_CLIENT_PIXEL_STORE_BIT);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    glPopClientAttrib();
    glGetIntegerv(GL_UNPACK_ROW_LENGTH, &n);
    check("client attributes are kept", n == 9);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    glPixelStorei(GL_UNPACK_SKIP_ROWS, 0);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS, 0);

    memset(back, 0xEE, sizeof(back));
    glPixelStorei(GL_PACK_ROW_LENGTH, 6);
    glGetTexImage(GL_TEXTURE_2D, 0, GL_RGBA, GL_UNSIGNED_BYTE, back);
    glPixelStorei(GL_PACK_ROW_LENGTH, 0);
    for (ok = 1, y = 0; y < 4; y++) for (x = 0; x < 6; x++) {
        GLubyte *p = &back[(y * 6 + x) * 4];
        if (x < 4) ok = ok && p[0] == x * 60 && p[1] == y * 60 && p[2] == 200 && p[3] == 255;
        else if (y < 3) ok = ok && p[0] == 0xEE && p[3] == 0xEE;
    }
    check("a texture comes back, and nothing beside it", ok && back[4 * 6 * 4] == 0xEE);

    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexEnvi(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_REPLACE);
    glEnable(GL_TEXTURE_2D);
    glBegin(GL_QUADS);
    glTexCoord2f(0, 0); glVertex2i(10, 120);
    glTexCoord2f(1, 0); glVertex2i(50, 120);
    glTexCoord2f(1, 1); glVertex2i(50, 160);
    glTexCoord2f(0, 1); glVertex2i(10, 160);
    glEnd();
    check("a textured square", pel(15, 125) == 0x0000C8 && pel(45, 135) == 0xB43CC8);

    glBindTexture(GL_TEXTURE_2D, names[1]);
    for (i = 0; i < 3 * 3; i++) memset(&wide[i / 3 * 12 + i % 3 * 3], i % 3 * 120, 3);
    check("mipmaps of 3x3 pels", gluBuild2DMipmaps(GL_TEXTURE_2D, GL_RGB, 3, 3, GL_RGB, GL_UNSIGNED_BYTE, wide) == 0);
    glGetTexLevelParameteriv(GL_TEXTURE_2D, 1, GL_TEXTURE_WIDTH, &n);
    glGetTexImage(GL_TEXTURE_2D, 2, GL_LUMINANCE, GL_UNSIGNED_BYTE, back);
    check("are 4, 2 and 1 wide", n == 2 && back[0] >= 118 && back[0] <= 122 && glGetError() == GL_NO_ERROR);
    glDisable(GL_TEXTURE_2D);
    glDeleteTextures(1, &names[1]);
    check("a deleted texture is none", !glIsTexture(names[1]) && glIsTexture(names[0]));

    glDrawPixels(2, 1, GL_RGBA, 0x8364 /* 5_6_5_REV */, wide);
    check("a type OpenGL 1.1 does not have", glGetError() == GL_INVALID_ENUM);
    glEnable(GL_DEPTH_TEST);
    glBegin(GL_POINTS);
    glVertex3f(70.5f, 130.5f, 0.5f);
    glEnd();
    glDisable(GL_DEPTH_TEST);
    glReadPixels(70, 130, 1, 1, GL_DEPTH_COMPONENT, GL_FLOAT, &depth);
    check("the depth buffer", is_near(depth, 0.25));

    glFeedbackBuffer(32, GL_2D, fed);
    glRenderMode(GL_FEEDBACK);
    glBegin(GL_POINTS);
    glVertex2f(12, 34);
    glEnd();
    n = glRenderMode(GL_RENDER);
    check("feedback", n == 3 && fed[0] == GL_POINT_TOKEN && is_near(fed[1], 12) && is_near(fed[2], 34));

    glSelectBuffer(32, hits);
    glRenderMode(GL_SELECT);
    glInitNames();
    glPushName(7);
    glRecti(0, 0, 5, 5);
    glLoadName(8);
    glRecti(-9, -9, -5, -5);
    glLoadName(9);
    glRecti(5, 5, 9, 9);
    n = glRenderMode(GL_RENDER);
    check("what is hit is told", n == 2 && hits[0] == 1 && hits[3] == 7 && hits[4] == 1 && hits[7] == 9);
}

/* The calls the SDK's headers and Open Watcom's have alike. */
static void utilities(void)
{
    static const GLubyte from[] = { 0, 100, 200, 100, 0, 0, 0, 0 };
    GLfloat to[2] = { 0, 0 };
    GLdouble model[16], proj[16], x = 0, y = 0, z = 0, a = 0, b = 0, c = 0;
    GLint view[4];
    GLUquadricObj *q = gluNewQuadric();

    glGetDoublev(GL_MODELVIEW_MATRIX, model);
    glGetDoublev(GL_PROJECTION_MATRIX, proj);
    glGetIntegerv(GL_VIEWPORT, view);
    check("a point's place in the window", gluProject(30, 40, 0, model, proj, view, &x, &y, &z) && is_near(x, 30) && is_near(y, 40) && is_near(z, 0.5));
    check("and back", gluUnProject(x, y, z, model, proj, view, &a, &b, &c) && is_near(a, 30) && is_near(b, 40) && is_near(c, 0));
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    check("half a picture's width", gluScaleImage(GL_LUMINANCE, 4, 1, GL_UNSIGNED_BYTE, from, 2, 1, GL_FLOAT, to) == 0
          && is_near(to[0], 50 / 255.0) && is_near(to[1], 150 / 255.0));
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    check("a format GLU does not know", gluScaleImage(1, 4, 1, GL_UNSIGNED_BYTE, from, 2, 1, GL_FLOAT, to) == GLU_INVALID_ENUM);
    glColor3f(0, 1, 0);
    glTranslatef(120, 180, 0);
    gluDisk(q, 10, 20, 16, 2);
    glLoadIdentity();
    check("a disk", q != NULL && pel(135, 180) == 0x00FF00 && pel(120, 180) == 0xFFFF00 && pel(145, 180) == 0xFFFF00);
    gluDeleteQuadric(q);
}

/* What programs seldom do, and errors, which must change nothing. */
static void edges(void)
{
    enum { MANY = 16384, DRAWN = 30000, PARTS = 4 };
    static const GLfloat overlapping[] = { 200.5f, 100.5f, 150.5f };
    static GLuint first[64], other[4];
    static GLubyte pels[64];
    GLfloat place[4], *arrays = calloc(MANY, PARTS * 4 * sizeof(GLfloat));
    GLushort *order = calloc(DRAWN, sizeof(GLushort));
    GLint n = 7;
    int i;

    /* Elements closer to each other than they are long. */
    glColor3f(0, 0, 1);
    glEnableClientState(GL_VERTEX_ARRAY);
    glVertexPointer(2, GL_FLOAT, sizeof(GLfloat), overlapping);
    glDrawArrays(GL_POINTS, 0, 2);
    check("elements that overlap", pel(200, 100) == 0x0000FF && pel(100, 150) == 0x0000FF);

    /* A draw larger than a message, none of whose arrays is. */
    if (check("memory for a large draw", arrays != NULL && order != NULL)) {
        for (i = 0; i < MANY; i++) {
            GLfloat *v = arrays + i * 4, *c = v + MANY * 4;
            v[0] = 210.5f, v[1] = 110.5f, v[3] = 1, c[1] = c[3] = 1;
        }
        for (i = 0; i < DRAWN; i++) order[i] = (GLushort)(i % MANY);
        glVertexPointer(4, GL_FLOAT, 0, arrays);
        glColorPointer(4, GL_FLOAT, 0, arrays + MANY * 4);
        glNormalPointer(GL_FLOAT, 0, arrays + MANY * 8);
        glTexCoordPointer(4, GL_FLOAT, 0, arrays + MANY * 12);
        glEnableClientState(GL_COLOR_ARRAY);
        glEnableClientState(GL_NORMAL_ARRAY);
        glEnableClientState(GL_TEXTURE_COORD_ARRAY);
        glDrawElements(GL_POINTS, DRAWN, GL_UNSIGNED_SHORT, order);
        check("a large draw", pel(210, 110) == 0x00FF00);
        glDisableClientState(GL_COLOR_ARRAY);
        glDisableClientState(GL_NORMAL_ARRAY);
        glDisableClientState(GL_TEXTURE_COORD_ARRAY);
    }
    glDisableClientState(GL_VERTEX_ARRAY);
    free(arrays);
    free(order);

    glPixelStorei(GL_UNPACK_ROW_LENGTH, 5);
    glRasterPos2i(20, 30);
    glDrawPixels(0, 2, GL_RGB, GL_UNSIGNED_BYTE, pels);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    check("a picture without width", glGetError() == GL_NO_ERROR);
    glBitmap(0, 0, 0, 0, 10, 5, NULL);
    glGetFloatv(GL_CURRENT_RASTER_POSITION, place);
    check("a bitmap that only moves on", is_near(place[0], 30) && is_near(place[1], 35));
    glBitmap(8, 8, 0, 0, 0, 0, NULL);
    check("one that is nowhere", glGetString(GL_VERSION) != NULL);

    glGetIntegerv(0x1234, &n);
    check("an error writes nothing", n == 7 && glGetError() == GL_INVALID_ENUM && glGetError() == GL_NO_ERROR);

    glSelectBuffer(64, first);
    glRenderMode(GL_SELECT);
    glSelectBuffer(4, other);
    check("no other buffer while it selects", glGetError() == GL_INVALID_OPERATION);
    glInitNames();
    glPushName(7);
    glRecti(0, 0, 5, 5);
    n = glRenderMode(GL_RENDER);
    check("the hits are in the first", n == 1 && first[0] == 1 && first[3] == 7 && other[0] == 0 && other[3] == 0);
    glSelectBuffer(0x7FFFFFFF, first);
    check("a buffer larger than all", glGetError() != GL_NO_ERROR && glGetString(GL_VERSION) != NULL);
    gluBuild2DMipmaps(GL_TEXTURE_1D, GL_RGB, 2, 2, GL_RGB, GL_UNSIGNED_BYTE, pels);
    check("a row of two rows", glGetError() == GL_INVALID_ENUM && glGetString(GL_VERSION) != NULL);
    while (glGetError() != GL_NO_ERROR);
}

/* Buffers, windows and more than one context. */
static void buffers(void)
{
    int one[] = { PGL_RGBA, PGL_SINGLEBUFFER, 0 };
    HGC second, single;
    GLuint list = glGenLists(1);
    GLint v[4], drawn = 0;

    glReadBuffer(GL_FRONT);
    check("the front buffer is empty", pel(15, 15) == 0);
    pglSwapBuffers(hab, client);
    check("a swap brings the back one there", pel(15, 15) == 0xFF0000);
    glReadBuffer(GL_BACK);
    glDrawBuffer(GL_FRONT_AND_BACK);
    glClearColor(0, 0, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glReadBuffer(GL_FRONT);
    check("both are drawn into", pel(9, 9) == 0x0000FF);
    glReadBuffer(GL_BACK);
    check("the back one too", pel(9, 9) == 0x0000FF);
    glDrawBuffer(GL_AUX0);
    check("there is no third", glGetError() != GL_NO_ERROR);
    glDrawBuffer(GL_BACK);

    glNewList(list, GL_COMPILE);
    glColor3f(1, 1, 1);
    glRecti(-1, -1, 1, 1);
    glEndList();
    second = pglCreateContext(hab, *pglQueryConfigs(hab), context, FALSE);
    single = pglCreateContext(hab, pglChooseConfig(hab, one), 0, TRUE);
    check("two more contexts", second != 0 && single != 0 && second != single && pglIsIndirect(hab, second) == 1);
    check("a current context is not destroyed", pglDestroyContext(hab, context) && glGetError() == GL_NO_ERROR && pglGetCurrentContext(hab) == context);
    check("the second is current", pglMakeCurrent(hab, second, client));
    check("it shares the lists", glIsList(list));
    glCallList(list);
    check("and draws them", pel(20, 20) == 0xFFFFFF);
    check("the single buffer's is current", pglMakeCurrent(hab, single, client) && !glIsList(list));
    glClearColor(0, 1, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glFlush();
    check("it has no back buffer", pel(20, 20) == 0x00FF00 && (glDrawBuffer(GL_BACK), glGetError()) == GL_INVALID_OPERATION);
    check("the first has its own state", pglMakeCurrent(hab, context, client) && pel(9, 9) == 0x0000FF);
    check("the others are destroyed", pglDestroyContext(hab, second) && pglDestroyContext(hab, single) && !pglDestroyContext(hab, single));

    /* A window of another size, while a list is made. */
    glGetIntegerv(GL_VIEWPORT, v);
    glNewList(list, GL_COMPILE);
    WinSetWindowPos(frame, 0, 0, 0, WIDTH + 60, HEIGHT + 40, SWP_SIZE);
    glViewport(0, 0, v[2], v[3]);
    glEndList();
    glDrawBuffer(GL_FRONT);
    glCallList(list);
    glGetIntegerv(GL_DRAW_BUFFER, &drawn);
    check("a list has only its own calls", drawn == GL_FRONT);
    glDrawBuffer(GL_BACK);
    glViewport(0, 0, v[2] + 60, v[3] + 40);
    glClearColor(1, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    check("its buffers grow with it", pel(v[2] + 50, v[3] + 30) == 0xFF0000);
    check("no error is left", glGetError() == GL_NO_ERROR);
}

/* A lit ball on a disk before a wall with a picture. */
static void scene(void)
{
    static const GLfloat light[] = { -3, 5, 6, 0 }, red[] = { 0.8f, 0.15f, 0.1f, 1 }, white[] = { 1, 1, 1, 1 }, green[] = { 0.2f, 0.6f, 0.3f, 1 };
    static GLubyte board[8 * 8 * 3];
    GLUquadricObj *q = gluNewQuadric();
    GLint v[4];
    int i;

    for (i = 0; i < 64; i++) memset(&board[i * 3], (i + i / 8) % 2 ? 230 : 90, 3);
    glGetIntegerv(GL_VIEWPORT, v);
    glClearColor(0.1f, 0.1f, 0.3f, 1);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    glMatrixMode(GL_PROJECTION);
    glLoadIdentity();
    gluPerspective(40, (GLdouble)v[2] / v[3], 1, 50);
    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
    gluLookAt(0, 3, 9, 0, 0.5, 0, 0, 1, 0);
    glEnable(GL_DEPTH_TEST);

    glEnable(GL_TEXTURE_2D);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, WRAP);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, WRAP);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGB, 8, 8, 0, GL_RGB, GL_UNSIGNED_BYTE, board);
    glBegin(GL_QUADS);
    glTexCoord2f(0, 0); glVertex3f(-4, -1, -3);
    glTexCoord2f(1, 0); glVertex3f(4, -1, -3);
    glTexCoord2f(1, 1); glVertex3f(4, 3, -3);
    glTexCoord2f(0, 1); glVertex3f(-4, 3, -3);
    glEnd();
    glDisable(GL_TEXTURE_2D);

    glEnable(GL_LIGHTING);
    glEnable(GL_LIGHT0);
    glLightfv(GL_LIGHT0, GL_POSITION, light);
    glMaterialfv(GL_FRONT, GL_SPECULAR, white);
    glMaterialf(GL_FRONT, GL_SHININESS, 50);
    glMaterialfv(GL_FRONT, GL_AMBIENT_AND_DIFFUSE, red);
    glPushMatrix();
    glTranslatef(0, 0.5f, 0);
    gluSphere(q, 1.2, 32, 16);
    glPopMatrix();
    glMaterialfv(GL_FRONT, GL_AMBIENT_AND_DIFFUSE, green);
    glTranslatef(0, -0.8f, 0);
    glRotatef(-90, 1, 0, 0);
    gluDisk(q, 0, 3, 32, 4);
    glDisable(GL_LIGHTING);
    gluDeleteQuadric(q);
    check("the scene is drawn", pel(v[2] / 2, v[3] / 2) >> 16 > 60 && glGetError() == GL_NO_ERROR);
    pglSwapBuffers(hab, client);
}

/* The graphics process dies: OpenGL does nothing any more, until there is a
 * new context. */
static void lose_it(void)
{
    int wanted[] = { PGL_RGBA, 0 };
    HGC old = context;
    int i;

    printf("waiting to lose it\n");
    fflush(stdout);
    for (i = 0; i < 400 && glGetString(GL_VERSION) != NULL; i++) DosSleep(50);
    check("OpenGL is gone", glGetString(GL_VERSION) == NULL);
    for (i = 0; i < 9 && glGetError() != GL_NO_ERROR; i++);
    check("errors come to an end", i < 9);
    check("a new context has a new process", (context = pglCreateContext(hab, pglChooseConfig(hab, wanted), 0, TRUE)) != 0);
    check("and is current", pglMakeCurrent(hab, context, client) && glGetString(GL_VERSION) != NULL);
    check("the old one cannot be", !pglMakeCurrent(hab, old, client));
    check("the new one is again", pglDestroyContext(hab, old) && pglMakeCurrent(hab, context, client));
    glClearColor(0, 1, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    check("and draws", pel(5, 5) == 0x00FF00);
    WinPostMsg(client, WM_QUIT, 0, 0);
}

int main(int argc, char **argv)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    QMSG qmsg;
    HMQ hmq;

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, "GLTest", window_proc, CS_SIZEREDRAW | CS_MOVENOTIFY, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, "GLTest", "OpenGL", 0, NULLHANDLE, 1, &client);
    WinSetWindowPos(frame, HWND_TOP, 60, 200, WIDTH, HEIGHT, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);

    if (start()) printf("     on %s\n", glGetString(GL_RENDERER));
    if (context != 0 && argc > 1 && strcmp(argv[1], "lost") == 0) {
        lose_it();
    } else if (context != 0) {
        state();
        drawing();
        memory();
        utilities();
        edges();
        buffers();
        scene();
    } else if (failures == 0) {
        printf("skip gl_test: no OpenGL here\n");
    }
    if (failures == 0) printf("gl_test: all checks passed\n");
    else printf("gl_test: %d checks FAILED\n", failures);
    fflush(stdout);

    while (WinGetMsg(hab, &qmsg, 0, 0, 0)) WinDispatchMsg(hab, &qmsg);
    if (context != 0) {
        pglMakeCurrent(hab, 0, 0);
        check("the context ends", pglDestroyContext(hab, context));
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    printf("gl_test: closed\n");
    return failures != 0;
}
