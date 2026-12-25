/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gl_pgl_test - what PGL has besides contexts (ADR-0217): GPI and OpenGL
 * drawing by turns into one window, fonts as display lists, state copied
 * from one context to another, and accumulation buffers. What is drawn is
 * read back pel by pel. In the end there is a scene of all of it, which
 * stays until the window is closed. samples/we_gl_pgl_test builds the same
 * source as a WE program. */

#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <GL/gl.h>
#include <GL/pgl.h>

#define WIDTH 400
#define HEIGHT 240
#define LISTS 1000
#define FONT_ID 5L

static int failures;
static HAB hab;
static HWND frame, client;
static HGC context, direct;

static int check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) failures++;
    return ok;
}

static ULONG pel(int x, int y)
{
    GLubyte p[4] = { 1, 2, 3, 4 };
    glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p);
    return (ULONG)p[0] << 16 | (ULONG)p[1] << 8 | p[2];
}

/* Whether the pel is this one, each part give or take 2. */
static int is_pel(int x, int y, ULONG want)
{
    ULONG has = pel(x, y);
    int shift;
    for (shift = 0; shift < 24; shift += 8) {
        int d = (int)(has >> shift & 0xFF) - (int)(want >> shift & 0xFF);
        if (d < -2 || d > 2) { printf("     %d,%d is %06lX\n", x, y, (unsigned long)has); return 0; }
    }
    return 1;
}

static void box(int x0, int y0, int x1, int y1) { glRecti(x0, y0, x1, y1); }

static void gpi_box(HPS hps, LONG color, LONG x0, LONG y0, LONG x1, LONG y1)
{
    POINTL p;
    GpiSetColor(hps, color);
    p.x = x0; p.y = y0;
    GpiMove(hps, &p);
    p.x = x1; p.y = y1;
    GpiBox(hps, DRO_FILL, &p, 0, 0);
}

/* The pel as 0xRRGGBB. */
static LONG gpi_pel(HPS hps, LONG x, LONG y)
{
    POINTL p;
    LONG color;
    p.x = x; p.y = y;
    GpiCreateLogColorTable(hps, 0, LCOLF_RGB, 0, 0, NULL);
    color = GpiQueryPel(hps, &p);
    GpiCreateLogColorTable(hps, LCOL_RESET, 0, 0, 0, NULL);
    return color;
}

static void ready(HGC of)
{
    pglMakeCurrent(hab, of, client);
    glMatrixMode(GL_PROJECTION);
    glLoadIdentity();
    glOrtho(0, WIDTH, 0, HEIGHT, -1, 1);
    glMatrixMode(GL_MODELVIEW);
}

/* ---- GPI in OpenGL's window ---- */

static void with_gpi(void)
{
    HPS hps, again = 0;
    HBITMAP bitmap = 0;
    BITMAPINFOHEADER info;
    SWP was;

    check("the context is an indirect one", pglIsIndirect(hab, context) == 1);
    glClearColor(0, 0, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glColor3ub(255, 0, 0);
    box(0, 0, 100, 100);
    pglSwapBuffers(hab, client);
    hps = pglWaitGL(hab);
    check("pglWaitGL gives a presentation space", hps != 0);
    check("GPI sees what OpenGL drew", gpi_pel(hps, 50, 50) == 0xFF0000 && gpi_pel(hps, 150, 50) == 0x0000FF);
    gpi_box(hps, CLR_GREEN, 50, 50, 149, 149);
    pglWaitPM(hab);
    glReadBuffer(GL_FRONT);
    check("OpenGL sees what GPI drew, in front", pel(60, 60) == 0x00FF00 && pel(140, 140) == 0x00FF00 && pel(20, 20) == 0xFF0000 && pel(200, 200) == 0x0000FF);
    glReadBuffer(GL_BACK);
    pglWaitPM(hab);
    glDrawBuffer(GL_FRONT);
    glColor3ub(255, 255, 255);
    box(100, 100, 120, 120);
    glDrawBuffer(GL_BACK);
    check("by turns, both are there", pglWaitGL(hab) == hps && gpi_pel(hps, 110, 110) == 0xFFFFFF
          && gpi_pel(hps, 60, 60) == 0x00FF00);
    pglWaitPM(hab);

    check("the front bitmap is grabbed", pglGrabFrontBitmap(hab, &again, &bitmap) && again == hps && bitmap != 0);
    memset(&info, 0, sizeof info);
    check("it is of the window's size", GpiQueryBitmapParameters(bitmap, &info) && info.cx == WIDTH && info.cy == HEIGHT);
    check("and released once", pglReleaseFrontBitmap(hab) && !pglReleaseFrontBitmap(hab));

    glClearColor(1, 1, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    pglSwapBuffers(hab, client);
    check("a later picture of OpenGL's takes its place", pglWaitGL(hab) == hps && gpi_pel(hps, 60, 60) == 0xFFFF00);
    glClearColor(0, 1, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    pglSwapBuffers(hab, client);
    pglWaitPM(hab);
    glReadBuffer(GL_FRONT);
    check("and is not lost to one GPI left alone", pel(60, 60) == 0x00FFFF);
    glReadBuffer(GL_BACK);

    WinQueryWindowPos(frame, &was);
    WinSetWindowPos(frame, 0, 0, 0, was.cx + 40, was.cy + 20, SWP_SIZE);
    hps = pglWaitGL(hab);
    pglGrabFrontBitmap(hab, &again, &bitmap);
    check("a larger window has a larger one", hps == again && GpiQueryBitmapParameters(bitmap, &info) && info.cx == WIDTH + 40 && info.cy == HEIGHT + 20);
    pglReleaseFrontBitmap(hab);
    WinSetWindowPos(frame, 0, 0, 0, was.cx, was.cy, SWP_SIZE);

    pglMakeCurrent(hab, direct, client);
    check("a direct context has none", pglWaitGL(hab) == 0 && !pglGrabFrontBitmap(hab, &again, &bitmap));
    pglWaitPM(hab);
    pglMakeCurrent(hab, 0, 0);
    check("nor is there one without a context", pglWaitGL(hab) == 0 && !pglReleaseFrontBitmap(hab));
}

/* ---- fonts ---- */

/* The lit pels of a part of the window, and where the outermost are. */
static int lit(int x0, int y0, int w, int h, int *left, int *low)
{
    static GLubyte p[WIDTH * HEIGHT];
    int x, y, n = 0;
    *left = *low = 1000;
    glReadPixels(x0, y0, w, h, GL_RED, GL_UNSIGNED_BYTE, p);
    for (y = 0; y < h; y++)
        for (x = 0; x < w; x++)
            if (p[y * w + x] > 127) {
                n++;
                if (x < *left) *left = x;
                if (y < *low) *low = y;
            }
    return n;
}

static void write_at(int x, int y, const char *text)
{
    glRasterPos2i(x, y);
    glListBase(LISTS);
    glCallLists((GLsizei)strlen(text), GL_UNSIGNED_BYTE, text);
}

static FATTRS wanted;

static void fonts(void)
{
    HPS hps = WinGetPS(client);
    POINTL box_of[TXTBOX_COUNT];
    GLfloat at[4];
    int left, low, n, m;

    memset(&wanted, 0, sizeof wanted);
    wanted.usRecordLength = sizeof wanted;
    strcpy((char *)wanted.szFacename, "Helvetica");
    wanted.lMaxBaselineExt = 32;
    wanted.lAveCharWidth = 14;
    wanted.usCodePage = 850;
    GpiCreateLogFont(hps, NULL, FONT_ID, &wanted);
    pglMakeCurrent(hab, 0, 0);
    check("no lists without a context", !pglUseFont(hab, hps, &wanted, FONT_ID, 32, 96, LISTS + 32));
    ready(context);
    check("lists of a font", pglUseFont(hab, hps, &wanted, FONT_ID, 32, 96, LISTS + 32) && glIsList(LISTS + 'A') && glIsList(LISTS + 127) && !glIsList(LISTS + 128));
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glColor3ub(255, 255, 255);
    write_at(20, 100, "HE");
    n = lit(0, 0, WIDTH, HEIGHT, &left, &low);
    check("letters stand on the line", n > 60 && low == 100 && left >= 20 && left <= 26);
    GpiSetCharSet(hps, FONT_ID);
    GpiQueryTextBox(hps, 2, (PCH)"HE", TXTBOX_COUNT, box_of);
    glGetFloatv(GL_CURRENT_RASTER_POSITION, at);
    check("and are as wide as GPI's", at[0] - 20 - box_of[TXTBOX_CONCAT].x < 2.5f && box_of[TXTBOX_CONCAT].x - at[0] + 20 < 2.5f);
    glClear(GL_COLOR_BUFFER_BIT);
    write_at(20, 100, "gp");
    m = lit(0, 0, WIDTH, HEIGHT, &left, &low);
    check("some reach below it", m > 40 && low < 98 && low > 85);
    glClear(GL_COLOR_BUFFER_BIT);
    write_at(20, 100, "\x7F ");
    check("what is no character draws nothing", lit(0, 0, WIDTH, HEIGHT, &left, &low) == 0 && glGetError() == GL_NO_ERROR);
    glNewList(LISTS + 300, GL_COMPILE);
    check("none are made within another list", !pglUseFont(hab, hps, &wanted, FONT_ID, 32, 96, LISTS + 32));
    glEndList();
    glDeleteLists(LISTS, 256);
    check("the font by its number alone", pglUsePMBitmapFont(hab, FONT_ID, 32, 96, LISTS + 32) && !pglUsePMBitmapFont(hab, 77, 32, 96, LISTS + 32));
    glClear(GL_COLOR_BUFFER_BIT);
    write_at(20, 100, "HE");
    check("draws the same", lit(0, 0, WIDTH, HEIGHT, &left, &low) == n);
    GpiSetCharSet(hps, 0);
    WinReleasePS(hps);
}

/* ---- state from one context to another ---- */

#define STATES 8
static const GLenum values[] = { /* one or more of each group */
    GL_POINT_SIZE, GL_LINE_WIDTH, GL_LINE_STIPPLE_PATTERN, GL_LINE_STIPPLE_REPEAT, GL_POLYGON_MODE, GL_CULL_FACE_MODE, GL_FRONT_FACE,
    GL_POLYGON_OFFSET_FACTOR, GL_POLYGON_OFFSET_UNITS, GL_RED_SCALE, GL_BLUE_BIAS, GL_INDEX_SHIFT, GL_ZOOM_X, GL_ZOOM_Y, GL_SHADE_MODEL,
    GL_LIGHT_MODEL_AMBIENT, GL_FOG_MODE, GL_FOG_DENSITY, GL_FOG_END, GL_DEPTH_FUNC, GL_DEPTH_WRITEMASK, GL_DEPTH_CLEAR_VALUE,
    GL_ACCUM_CLEAR_VALUE, GL_STENCIL_FUNC, GL_STENCIL_REF, GL_STENCIL_VALUE_MASK, GL_STENCIL_FAIL, GL_STENCIL_PASS_DEPTH_FAIL,
    GL_STENCIL_PASS_DEPTH_PASS, GL_STENCIL_CLEAR_VALUE, GL_STENCIL_WRITEMASK, GL_VIEWPORT, GL_SCISSOR_BOX, GL_DEPTH_RANGE, GL_ALPHA_TEST_FUNC,
    GL_ALPHA_TEST_REF, GL_BLEND_SRC, GL_LOGIC_OP_MODE, GL_COLOR_CLEAR_VALUE, GL_PERSPECTIVE_CORRECTION_HINT, GL_FOG_HINT, GL_MAP1_GRID_DOMAIN,
    GL_MAP1_GRID_SEGMENTS, GL_MAP2_GRID_DOMAIN, GL_MAP2_GRID_SEGMENTS, GL_LIST_BASE, GL_CURRENT_NORMAL, GL_CURRENT_TEXTURE_COORDS, GL_EDGE_FLAG };
#define ALL (STATES + (int)(sizeof values / sizeof values[0]) + 1)

/* Another value for each of them than the first. */
static void set_values(void)
{
    static const GLfloat ambient[4] = { 0.5f, 0.25f, 0.125f, 1 };
    GLubyte stipple[128];
    memset(stipple, 0x5A, sizeof stipple);
    glPointSize(5); glLineStipple(3, 0x1234); glPolygonMode(GL_BACK, GL_LINE); glCullFace(GL_FRONT); glFrontFace(GL_CW);
    glPolygonOffset(1.5f, 2.5f); glPolygonStipple(stipple);
    glPixelTransferf(GL_RED_SCALE, 0.5f); glPixelTransferf(GL_BLUE_BIAS, 0.25f); glPixelTransferi(GL_INDEX_SHIFT, 2); glPixelZoom(2, 3);
    glShadeModel(GL_FLAT); glLightModelfv(GL_LIGHT_MODEL_AMBIENT, ambient);
    glFogi(GL_FOG_MODE, GL_LINEAR); glFogf(GL_FOG_DENSITY, 0.5f); glFogf(GL_FOG_END, 9);
    glDepthFunc(GL_GEQUAL); glDepthMask(0); glClearDepth(0.5); glClearAccum(0.5f, 0.25f, -0.5f, 1);
    glStencilFunc(GL_LESS, 3, 0x0F); glStencilOp(GL_ZERO, GL_REPLACE, GL_INVERT); glClearStencil(7); glStencilMask(0x3F);
    glViewport(1, 2, 30, 40); glScissor(5, 6, 70, 80); glDepthRange(0.25, 0.75);
    glAlphaFunc(GL_GREATER, 0.5f); glLogicOp(GL_XOR); glClearColor(0.25f, 0.5f, 0.75f, 1);
    glHint(GL_PERSPECTIVE_CORRECTION_HINT, GL_NICEST); glHint(GL_FOG_HINT, GL_FASTEST);
    glMapGrid1f(7, 0.25f, 2); glMapGrid2f(3, 0.5f, 1.5f, 5, 2, 3); glListBase(77);
    glNormal3f(0, 1, 0); glTexCoord4f(0.5f, 0.25f, 0.125f, 2); glEdgeFlag(0);
    glTexEnvi(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_DECAL);
}

static int reads_same(int ask)
{
    static GLfloat was[ALL][16];
    static GLubyte pattern[128];
    GLfloat now[ALL][16];
    GLubyte stipple[128];
    int i;
    memset(now, 0, sizeof now);
    glGetFloatv(GL_CURRENT_COLOR, now[0]);
    glGetFloatv(GL_LINE_WIDTH, now[1]);
    glGetLightfv(GL_LIGHT2, GL_POSITION, now[2]);
    glGetMaterialfv(GL_BACK, GL_SPECULAR, now[3]);
    glGetFloatv(GL_FOG_COLOR, now[4]);
    glGetFloatv(GL_BLEND_DST, now[5]);
    glGetFloatv(GL_COLOR_WRITEMASK, now[6]);
    glGetTexGenfv(GL_S, GL_EYE_PLANE, now[7]);
    for (i = 0; i < ALL - 1 - STATES; i++) glGetFloatv(values[i], now[STATES + i]);
    glGetTexEnvfv(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, now[ALL - 1]);
    glGetPolygonStipple(stipple);
    if (!ask) { memcpy(was, now, sizeof was); memcpy(pattern, stipple, sizeof pattern); }
    if (memcmp(pattern, stipple, sizeof pattern) != 0) { puts("     the stipple differs"); return 0; }
    for (i = 0; i < ALL; i++) if (memcmp(was[i], now[i], sizeof now[i]) != 0) printf("     the state %d differs\n", i);
    return memcmp(was, now, sizeof was) == 0;
}

static void copies(PVISUALCONFIG config)
{
    static GLfloat place[4] = { 1, 2, 3, 1 }, shine[4] = { 0.25f, 0.5f, 0.75f, 1 }, plane[4] = { 1, 0, 2, 0 };
    HGC other = pglCreateContext(hab, config, 0, TRUE), fresh = pglCreateContext(hab, config, 0, TRUE);
    GLint mode = 0, depth = 0;
    GLfloat width = 0, matrix[16];

    /* (A context gets its first viewport from its first window.) */
    pglMakeCurrent(hab, other, client);
    pglMakeCurrent(hab, context, client);
    glPushAttrib(GL_ALL_ATTRIB_BITS);
    glPushMatrix();
    glRotatef(90, 0, 0, 1);
    glColor4f(0.125f, 0.25f, 0.5f, 1);
    glLineWidth(3);
    glLightfv(GL_LIGHT2, GL_POSITION, place);
    glEnable(GL_LIGHT2);
    glMaterialfv(GL_BACK, GL_SPECULAR, shine);
    glFogfv(GL_FOG_COLOR, shine);
    glBlendFunc(GL_ONE, GL_DST_ALPHA);
    glColorMask(1, 0, 1, 0);
    glTexGenfv(GL_S, GL_EYE_PLANE, plane);
    set_values();
    glMatrixMode(GL_TEXTURE);
    reads_same(0);
    glMatrixMode(GL_MODELVIEW);
    glPopMatrix();
    check("not to the current context", !pglCopyContext(hab, other, context, GL_ALL_ATTRIB_BITS));
    check("nor to none", !pglCopyContext(hab, context, 999, GL_ALL_ATTRIB_BITS));
    check("state is copied", pglCopyContext(hab, context, other, GL_ALL_ATTRIB_BITS & ~GL_LINE_BIT));
    glPopAttrib();
    pglMakeCurrent(hab, other, client);
    glGetFloatv(GL_LINE_WIDTH, &width);
    glGetIntegerv(GL_MATRIX_MODE, &mode);
    check("but for what was left out", width == 1 && mode == GL_MODELVIEW);
    glLineWidth(3);
    glLineStipple(3, 0x1234);
    check("the other context has it", reads_same(1) && glIsEnabled(GL_LIGHT2) && glGetError() == GL_NO_ERROR);
    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
    glTranslatef(5, 0, 0);
    pglMakeCurrent(hab, context, client);
    pglCopyContext(hab, context, other, GL_ENABLE_BIT | GL_TRANSFORM_BIT);
    pglMakeCurrent(hab, other, client);
    glGetFloatv(GL_MODELVIEW_MATRIX, matrix);
    glGetIntegerv(GL_MODELVIEW_STACK_DEPTH, &depth);
    check("its matrices are its own, and nothing else changes", !glIsEnabled(GL_LIGHT2) && matrix[12] == 5 && depth == 1 && glGetError() == GL_NO_ERROR);
    /* To a context that never had a window: its buffers are chosen too. */
    pglMakeCurrent(hab, context, client);
    glDrawBuffer(GL_FRONT);
    check("to a new context too", pglCopyContext(hab, context, fresh, GL_COLOR_BUFFER_BIT));
    glBegin(GL_POINTS);
    check("not between glBegin and glEnd", !pglCopyContext(hab, context, fresh, GL_ALL_ATTRIB_BITS));
    glEnd();
    glGetError();
    glDrawBuffer(GL_BACK);
    pglMakeCurrent(hab, fresh, client);
    glGetIntegerv(GL_DRAW_BUFFER, &mode);
    glGetIntegerv(GL_READ_BUFFER, &depth);
    check("which draws where the other did", mode == GL_FRONT && depth == GL_BACK);
    pglMakeCurrent(hab, 0, 0);
    pglDestroyContext(hab, other);
    pglDestroyContext(hab, fresh);
    ready(context);
}

/* ---- accumulation ---- */

static void accumulates(void)
{
    GLint bits = 0, i;

    glGetIntegerv(GL_ACCUM_RED_BITS, &bits);
    check("the accumulation buffer has 16 bits", bits == 16);
    glClearAccum(0, 0, 0, 0);
    glClear(GL_ACCUM_BUFFER_BIT);
    for (i = 0; i < 4; i++) { /* One picture of four, a box in another place each time. */
        glClearColor(0, 0, 0.5f, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        glColor3ub(255, 0, 0);
        box(i * 20, 0, i * 20 + 80, 80);
        glAccum(GL_ACCUM, 0.25f);
    }
    glClear(GL_COLOR_BUFFER_BIT);
    glAccum(GL_RETURN, 1);
    check("four pictures are blended", is_pel(70, 40, 0xFF0000) && is_pel(10, 40, 0x400060) && is_pel(30, 40, 0x800040) && is_pel(200, 200, 0x000080));
    glEnable(GL_SCISSOR_TEST);
    glScissor(0, 0, 100, 100);
    glAccum(GL_MULT, 0.5f);
    glAccum(GL_ADD, 0.25f);
    glDisable(GL_SCISSOR_TEST);
    glColorMask(1, 1, 0, 1);
    glAccum(GL_RETURN, 1);
    glColorMask(1, 1, 1, 1);
    check("within the scissor box and the colour mask", is_pel(70, 40, 0xBF4000) && is_pel(200, 200, 0x000080));
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glClearAccum(1, 0, 0, 0);
    glClear(GL_ACCUM_BUFFER_BIT);
    glAccum(GL_RETURN, 0.5f);
    check("cleared to a colour, returned at half", is_pel(300, 100, 0x800000));
    glColor3ub(0, 255, 0);
    glRecti(0, 0, WIDTH, HEIGHT);
    glAccum(GL_LOAD, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glAccum(GL_RETURN, 1);
    check("loaded and returned", is_pel(300, 100, 0x00FF00) && glGetError() == GL_NO_ERROR);
    glAccum(GL_LOAD + 77, 1);
    check("a wrong operation is an error", glGetError() == GL_INVALID_ENUM);
}

/* ---- the scene that stays ---- */

static void scene(void)
{
    int i;
    HPS hps;
    POINTL at = { 24, 24 };

    /* Boxes in motion, */
    glClearAccum(0, 0, 0, 0);
    glClear(GL_ACCUM_BUFFER_BIT);
    for (i = 0; i < 8; i++) {
        glClearColor(0.1f, 0.12f, 0.2f, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        glColor3ub(240, 160, 40);
        box(40 + i * 14, 130, 100 + i * 14, 190);
        glAccum(GL_ACCUM, 0.125f);
    }
    glAccum(GL_RETURN, 1);
    /* a font of GPI's in OpenGL, */
    glColor3ub(255, 255, 255);
    write_at(24, 84, "OpenGL and GPI");
    pglSwapBuffers(hab, client);
    /* and GPI itself. */
    hps = pglWaitGL(hab);
    gpi_box(hps, CLR_DARKCYAN, 16, 12, 384, 60);
    GpiSetColor(hps, CLR_YELLOW);
    GpiCharStringAt(hps, &at, 26, (PCH)"Drawn by GPI in its window");
    pglWaitPM(hab);
}

static MRESULT EXPENTRY window_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) { /* The front buffer is still there. */
        WinEndPaint(WinBeginPaint(hwnd, NULLHANDLE, NULL));
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    int attributes[] = { PGL_RGBA, PGL_DOUBLEBUFFER, PGL_ACCUM_RED_SIZE, 16, PGL_ACCUM_ALPHA_SIZE, 8, 0 };
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    PVISUALCONFIG config;
    HMQ hmq;
    QMSG qmsg;
    RECTL r = { 0, 0, WIDTH, HEIGHT };

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, (PSZ)"PglTest", window_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PSZ)"PglTest", (PSZ)"PGL", 0, NULLHANDLE, 1, &client);
    WinCalcFrameRect(frame, &r, FALSE);
    WinSetWindowPos(frame, HWND_TOP, 60, 80, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);

    config = pglQueryCapability(hab) ? pglChooseConfig(hab, attributes) : NULL;
    if (config == NULL) puts("skip gl_pgl_test: no OpenGL here");
    else {
        check("a configuration with an accumulation buffer", config->accumRedSize == 16 && config->accumAlphaSize == 16);
        context = pglCreateContext(hab, config, 0, FALSE);
        direct = pglCreateContext(hab, config, 0, TRUE);
        ready(context);
        with_gpi();
        fonts();
        copies(config);
        accumulates();
        scene();
        puts(failures ? "gl_pgl_test: FAILED" : "gl_pgl_test: all checks passed");
    }
    fflush(stdout);
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    if (config != NULL) {
        pglMakeCurrent(hab, 0, 0);
        pglDestroyContext(hab, context);
        pglDestroyContext(hab, direct);
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    puts("gl_pgl_test: closed");
    return failures != 0;
}
