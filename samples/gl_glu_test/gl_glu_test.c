/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gl_glu_test - the part of GLU that calls the program back, and NURBS
 * (ADR-0217): polygons with holes and crossings cut into triangles, their
 * parts told to callbacks that draw them, that begin another polygon, or that
 * leave by longjmp; curves and trimmed surfaces; errors. What is drawn is
 * read back pel by pel. In the end it draws all of it in a scene that stays
 * until the window is closed. samples/we_gl_glu_test builds the same source
 * as a WE program. */

#define INCL_WIN
#include <os2.h>
#include <math.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <GL/gl.h>
#include <GL/glu.h>
#include <GL/pgl.h>

#define SIZE 240
#define POINTS_MOST 64
#define CB(f) ((GLvoid (* APIENTRY)())(f))
/* The program's own data of a polygon, no address of anything. In a WE
 * program it is wider than 32 bits. */
#define OWN_DATA ((void *)((((size_t)0x1234) << (sizeof(void *) * 4)) + 0x5678))

static int failures;
static HAB hab;
static HWND frame, client;
static HGC context;

/* What the callbacks were told. */
static int begun, ended, corners, edges, fans, data_seen, combined, errors;
static GLenum last_error;
static GLdouble made[POINTS_MOST][3];
static jmp_buf away;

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

static void forget(void)
{
    begun = ended = corners = edges = fans = data_seen = combined = errors = 0;
    last_error = 0;
    glClear(GL_COLOR_BUFFER_BIT);
}

/* ---- the callbacks ---- */

static void APIENTRY on_begin(GLenum kind) { begun++; if (kind != GL_TRIANGLES) fans++; glBegin(kind); }
static void APIENTRY on_end(void) { ended++; glEnd(); }
static void APIENTRY on_edge(GLboolean flag) { edges++; glEdgeFlag(flag); }
static void APIENTRY on_vertex(void *data) { corners++; glVertex3dv((GLdouble *)data); }
static void APIENTRY on_error(GLenum error) { errors++; last_error = error; }

static void APIENTRY on_begin_data(GLenum kind, void *own) { data_seen += own == OWN_DATA; on_begin(kind); }
static void APIENTRY on_end_data(void *own) { data_seen += own == OWN_DATA; on_end(); }
static void APIENTRY on_vertex_data(void *data, void *own) { data_seen += own == OWN_DATA; on_vertex(data); }

/* A corner where two edges cross: made of up to four, with their weights. */
static void APIENTRY on_combine(GLdouble at[3], void *of[4], GLfloat weight[4], void **out)
{
    GLdouble *to = made[combined % POINTS_MOST], x = 0, y = 0;
    int i;
    for (i = 0; i < 4; i++) {
        if (of[i] == NULL) continue;
        x += weight[i] * ((GLdouble *)of[i])[0];
        y += weight[i] * ((GLdouble *)of[i])[1];
    }
    to[0] = at[0]; to[1] = at[1]; to[2] = at[2];
    if (fabs(x - at[0]) > 0.6 || fabs(y - at[1]) > 0.6) errors++;
    combined++;
    *out = to;
}

static void APIENTRY on_combine_data(GLdouble at[3], void *of[4], GLfloat weight[4], void **out, void *own)
{
    data_seen += own == OWN_DATA;
    on_combine(at, of, weight, out);
}

static void APIENTRY on_vertex_leave(void *data) { (void)data; longjmp(away, 1); }

static GLUtesselator *new_tess(void)
{
    GLUtesselator *t = gluNewTess();
    gluTessCallback(t, GLU_TESS_BEGIN, CB(on_begin));
    gluTessCallback(t, GLU_TESS_VERTEX, CB(on_vertex));
    gluTessCallback(t, GLU_TESS_END, CB(on_end));
    gluTessCallback(t, GLU_TESS_ERROR, CB(on_error));
    gluTessCallback(t, GLU_TESS_COMBINE, CB(on_combine));
    return t;
}

static void contour(GLUtesselator *t, GLdouble (*p)[3], int n)
{
    int i;
    gluTessBeginContour(t);
    for (i = 0; i < n; i++) gluTessVertex(t, p[i], p[i]);
    gluTessEndContour(t);
}

/* ---- the polygons ---- */

static GLdouble star[5][3] = { { 120, 220, 0 }, { 60, 30, 0 }, { 215, 150, 0 }, { 25, 150, 0 }, { 180, 30, 0 } };
static GLdouble outer[4][3] = { { 20, 20, 0 }, { 220, 20, 0 }, { 220, 220, 0 }, { 20, 220, 0 } };
static GLdouble hole[4][3] = { { 80, 80, 0 }, { 80, 160, 0 }, { 160, 160, 0 }, { 160, 80, 0 } };
static GLdouble blunt[5][3] = { { 20, 20, 0 }, { 220, 20, 0 }, { 220, 219, 0 }, { 219, 220, 0 }, { 20, 220, 0 } };
static GLdouble letter[6][3] = { { 20, 20, 0 }, { 200, 20, 0 }, { 200, 60, 0 }, { 60, 60, 0 }, { 60, 200, 0 }, { 20, 200, 0 } };

/* A second polygon, begun while the first is told. */
static GLUtesselator *inner;
static int inner_corners;
static void APIENTRY count_vertex(void *data) { (void)data; inner_corners++; }
static void APIENTRY on_end_nested(void)
{
    on_end();
    gluTessBeginPolygon(inner, NULL);
    contour(inner, letter, 6);
    gluTessEndPolygon(inner);
}

static void polygons(void)
{
    GLUtesselator *t = new_tess();
    GLdouble value = 0;
    GLdouble far_away[3] = { 1e200, 0, 0 };
    volatile int left = 0;

    check("a tessellator", t != NULL);
    glColor3ub(255, 255, 255);
    forget();
    gluTessBeginPolygon(t, NULL);
    contour(t, letter, 6);
    gluTessEndPolygon(t);
    check("an L is drawn by the program's callbacks", begun >= 1 && begun == ended && corners >= 6 && errors == 0
          && pel(40, 150) == 0xFFFFFF && pel(150, 40) == 0xFFFFFF && pel(120, 120) == 0 && glGetError() == 0);

    forget();
    gluTessProperty(t, GLU_TESS_WINDING_RULE, GLU_TESS_WINDING_ODD);
    gluTessBeginPolygon(t, NULL);
    contour(t, star, 5);
    gluTessEndPolygon(t);
    check("a star's edges cross in five corners", combined == 5 && errors == 0 && pel(120, 190) == 0xFFFFFF && pel(120, 120) == 0);
    forget();
    gluTessProperty(t, GLU_TESS_WINDING_RULE, GLU_TESS_WINDING_NONZERO);
    gluGetTessProperty(t, GLU_TESS_WINDING_RULE, &value);
    gluTessBeginPolygon(t, NULL);
    contour(t, star, 5);
    gluTessEndPolygon(t);
    check("another rule fills its middle", value == GLU_TESS_WINDING_NONZERO && pel(120, 190) == 0xFFFFFF && pel(120, 120) == 0xFFFFFF);

    forget();
    gluTessCallback(t, GLU_TESS_BEGIN_DATA, CB(on_begin_data));
    gluTessCallback(t, GLU_TESS_VERTEX_DATA, CB(on_vertex_data));
    gluTessCallback(t, GLU_TESS_END_DATA, CB(on_end_data));
    gluTessCallback(t, GLU_TESS_COMBINE_DATA, CB(on_combine_data));
    gluTessBeginPolygon(t, OWN_DATA);
    contour(t, star, 5);
    gluTessEndPolygon(t);
    check("a corner's data is the program's", begun >= 1 && combined == 5 && data_seen == begun + ended + corners + combined);
    gluTessCallback(t, GLU_TESS_BEGIN_DATA, NULL);
    gluTessCallback(t, GLU_TESS_VERTEX_DATA, NULL);
    gluTessCallback(t, GLU_TESS_END_DATA, NULL);
    gluTessCallback(t, GLU_TESS_COMBINE_DATA, NULL);

    forget();
    gluTessCallback(t, GLU_TESS_EDGE_FLAG, CB(on_edge));
    gluTessProperty(t, GLU_TESS_WINDING_RULE, GLU_TESS_WINDING_ODD);
    gluTessBeginPolygon(t, NULL);
    contour(t, outer, 4);
    contour(t, hole, 4);
    gluTessEndPolygon(t);
    check("a square with a hole, all in triangles", edges > 0 && fans == 0 && corners % 3 == 0 && corners == 24
          && pel(50, 120) == 0xFFFFFF && pel(120, 120) == 0);
    gluTessCallback(t, GLU_TESS_EDGE_FLAG, NULL);

    forget();
    gluTessProperty(t, GLU_TESS_BOUNDARY_ONLY, GL_TRUE);
    gluTessBeginPolygon(t, NULL);
    contour(t, outer, 4);
    contour(t, hole, 4);
    gluTessEndPolygon(t);
    check("only its two outlines", begun == 2 && corners == 8 && fans == 2 && pel(50, 120) == 0);
    gluTessProperty(t, GLU_TESS_BOUNDARY_ONLY, GL_FALSE);

    forget();
    gluBeginPolygon(t);
    { int i; for (i = 0; i < 4; i++) gluTessVertex(t, outer[i], outer[i]); }
    gluNextContour(t, GLU_INTERIOR);
    { int i; for (i = 0; i < 4; i++) gluTessVertex(t, hole[i], hole[i]); }
    gluEndPolygon(t);
    check("GLU 1.1's names do it too", errors == 0 && pel(50, 120) == 0xFFFFFF && pel(120, 120) == 0);

    forget();
    gluTessCallback(t, GLU_TESS_COMBINE, NULL);
    gluTessBeginPolygon(t, NULL);
    contour(t, star, 5);
    gluTessEndPolygon(t);
    check("without its combine callback a crossing is an error", errors == 1 && last_error == GLU_TESS_NEED_COMBINE_CALLBACK
          && gluErrorString(last_error) != NULL);
    gluTessCallback(t, GLU_TESS_COMBINE, CB(on_combine));
    forget();
    gluTessVertex(t, letter[0], NULL);
    check("a corner without a polygon is told of", errors >= 1 && last_error == GLU_TESS_MISSING_BEGIN_CONTOUR);
    gluTessEndPolygon(t);
    forget();
    gluTessProperty(t, 4711, 1);
    check("a wrong property is an error", errors == 1 && last_error == GLU_INVALID_ENUM);
    forget();
    gluTessBeginPolygon(t, NULL);
    gluTessBeginContour(t);
    gluTessVertex(t, far_away, far_away);
    check("so is a corner too far away", errors == 1 && last_error == GLU_TESS_COORD_TOO_LARGE);
    gluTessEndContour(t);
    gluTessEndPolygon(t);

    /* Two corners a pel apart are one, when the program allows for that. */
    forget();
    gluTessBeginPolygon(t, NULL);
    contour(t, blunt, 5);
    gluTessEndPolygon(t);
    value = corners;
    forget();
    gluTessProperty(t, GLU_TESS_TOLERANCE, 0.05);
    gluTessBeginPolygon(t, NULL);
    contour(t, blunt, 5);
    gluTessEndPolygon(t);
    check("a tolerance makes near corners one", errors == 0 && value == 9 && corners == 6 && pel(120, 120) == 0xFFFFFF);
    gluTessProperty(t, GLU_TESS_TOLERANCE, 0);

    /* A callback that uses GLU itself. */
    forget();
    inner = gluNewTess();
    gluTessCallback(inner, GLU_TESS_VERTEX, CB(count_vertex));
    gluTessCallback(t, GLU_TESS_END, CB(on_end_nested));
    gluTessBeginPolygon(t, NULL);
    contour(t, outer, 4);
    gluTessEndPolygon(t);
    check("a polygon within a callback", ended >= 1 && inner_corners >= 6 && pel(120, 120) == 0xFFFFFF);
    gluDeleteTess(inner);
    gluTessCallback(t, GLU_TESS_END, CB(on_end));

    /* A callback that does not come back. */
    forget();
    gluTessCallback(t, GLU_TESS_VERTEX, CB(on_vertex_leave));
    gluTessCallback(t, GLU_TESS_BEGIN, NULL);
    if (setjmp(away) == 0) {
        gluTessBeginPolygon(t, NULL);
        contour(t, outer, 4);
        gluTessEndPolygon(t);
    } else left = 1;
    gluTessCallback(t, GLU_TESS_VERTEX, CB(on_vertex));
    gluTessCallback(t, GLU_TESS_BEGIN, CB(on_begin));
    forget();
    gluTessBeginPolygon(t, NULL);
    contour(t, outer, 4);
    gluTessEndPolygon(t);
    check("a callback leaves by longjmp, and the next polygon is whole", left && errors == 0 && pel(120, 120) == 0xFFFFFF);
    gluDeleteTess(t);
}

static void quadrics(void)
{
    GLUquadric *q = gluNewQuadric();
    forget();
    gluQuadricCallback(q, GLU_ERROR, CB(on_error));
    gluSphere(q, 1.0, 1, 1);
    check("a sphere of one slice is an error", errors == 1 && last_error == GLU_INVALID_VALUE);
    gluQuadricDrawStyle(q, 1);
    check("so is a style there is not", errors == 2 && last_error == GLU_INVALID_ENUM);
    gluDeleteQuadric(q);
}

/* ---- NURBS ---- */

static GLfloat knots[8] = { 0, 0, 0, 0, 1, 1, 1, 1 };
static GLfloat arch[4][3] = { { 20, 40, 0 }, { 20, 240, 0 }, { 220, 240, 0 }, { 220, 40, 0 } };
/* The unit square, counterclockwise, and a hole in it, clockwise. */
static GLfloat border[5][2] = { { 0, 0 }, { 1, 0 }, { 1, 1 }, { 0, 1 }, { 0, 0 } };
static GLfloat window[5][2] = { { 0.3f, 0.3f }, { 0.3f, 0.7f }, { 0.7f, 0.7f }, { 0.7f, 0.3f }, { 0.3f, 0.3f } };

static void sheet(GLfloat to[4][4][3])
{
    int i, j;
    for (i = 0; i < 4; i++)
        for (j = 0; j < 4; j++) {
            to[i][j][0] = 20 + i * 200.0f / 3;
            to[i][j][1] = 20 + j * 200.0f / 3;
            to[i][j][2] = 0;
        }
}

static void nurbs(void)
{
    static GLfloat flat[4][4][3], rounded[9] = { 0, 0, 0, 0, 0.5f, 1, 1, 1, 1 };
    GLUnurbs *n = gluNewNurbsRenderer();
    static GLfloat steps[7] = { 0, 0, 1, 2, 3, 4, 4 };
    GLfloat value = 0, model[16], view[16];
    GLint x, y, lit = 0, port[4];

    check("a NURBS renderer", n != NULL);
    sheet(flat);
    gluNurbsCallback(n, GLU_ERROR, CB(on_error));
    gluNurbsProperty(n, GLU_SAMPLING_TOLERANCE, 25);
    gluGetNurbsProperty(n, GLU_SAMPLING_TOLERANCE, &value);
    check("its properties are kept", value == 25);

    forget();
    gluBeginCurve(n);
    gluNurbsCurve(n, 8, knots, 3, &arch[0][0], 4, GL_MAP1_VERTEX_3);
    gluEndCurve(n);
    /* Half-way, this one is at 3/4 of its middle points' height. */
    for (y = 185; y <= 195; y++) lit += pel(120, y) != 0;
    check("a curve passes where it should", errors == 0 && lit >= 1 && lit <= 3 && pel(120, 230) == 0 && pel(120, 100) == 0);

    forget();
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluEndSurface(n);
    check("a surface is filled", errors == 0 && pel(120, 120) == 0xFFFFFF && pel(30, 210) == 0xFFFFFF && pel(10, 120) == 0);

    forget();
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &border[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &window[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluEndSurface(n);
    check("trimmed, it has a window", errors == 0 && pel(50, 120) == 0xFFFFFF && pel(120, 120) == 0 && pel(75, 120) == 0xFFFFFF && pel(90, 120) == 0);

    /* The same window by a curve of its own, of straight pieces. */
    forget();
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &border[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluBeginTrim(n);
    gluNurbsCurve(n, 7, steps, 2, &window[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluEndSurface(n);
    check("a NURBS curve trims as well", errors == 0 && pel(50, 120) == 0xFFFFFF && pel(120, 120) == 0 && pel(75, 120) == 0xFFFFFF && pel(90, 120) == 0);
    forget();
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &border[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndSurface(n);
    check("a trim that is not ended is an error", errors >= 1 && last_error >= GLU_NURBS_ERROR1 && last_error <= GLU_NURBS_ERROR37);

    /* What is out of view is not drawn, and the program says what the view is. */
    glGetFloatv(GL_MODELVIEW_MATRIX, model);
    glGetFloatv(GL_PROJECTION_MATRIX, view);
    glGetIntegerv(GL_VIEWPORT, port);
    gluNurbsProperty(n, GLU_AUTO_LOAD_MATRIX, GL_FALSE);
    gluNurbsProperty(n, GLU_CULLING, GL_TRUE);
    for (x = 0; x < 2; x++) {
        forget();
        if (x == 1) model[12] += 10000;
        gluLoadSamplingMatrices(n, model, view, port);
        gluBeginSurface(n);
        gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
        gluEndSurface(n);
        check(x == 0 ? "culling leaves what is in view" : "and drops what the program's matrices put out of it", errors == 0 && pel(120, 120) == (x == 0 ? 0xFFFFFF : 0));
    }
    gluNurbsProperty(n, GLU_CULLING, GL_FALSE);
    gluNurbsProperty(n, GLU_AUTO_LOAD_MATRIX, GL_TRUE);

    forget();
    gluNurbsProperty(n, GLU_DISPLAY_MODE, GLU_OUTLINE_PATCH);
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &flat[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluEndSurface(n);
    for (lit = 0, x = 15; x <= 25; x++) lit += pel(x, 120) != 0;
    check("its outline alone", errors == 0 && lit >= 1 && lit <= 3 && pel(120, 121) == 0);
    gluNurbsProperty(n, GLU_DISPLAY_MODE, GLU_FILL);

    forget();
    gluBeginCurve(n);
    gluNurbsCurve(n, 8, knots, 3, &arch[0][0], 1, GL_MAP1_VERTEX_3);
    gluEndCurve(n);
    check("an order of one is refused", errors >= 1 && last_error == GLU_NURBS_ERROR1 && gluErrorString(last_error) != NULL);
    forget();
    rounded[4] = -1;
    gluBeginCurve(n);
    gluNurbsCurve(n, 9, rounded, 3, &flat[0][0][0], 4, GL_MAP1_VERTEX_3);
    gluEndCurve(n);
    check("so are knots that fall", errors >= 1 && last_error > GLU_NURBS_ERROR1 && last_error <= GLU_NURBS_ERROR37);
    check("OpenGL found no fault", glGetError() == GL_NO_ERROR);
    gluDeleteNurbsRenderer(n);
}

/* ---- the scene that stays ---- */

static void scene(void)
{
    static GLfloat hill[4][4][3];
    GLUtesselator *t = new_tess();
    GLUnurbs *n = gluNewNurbsRenderer();
    GLfloat light[4] = { 0.4f, 0.6f, 0.8f, 0 };

    glClearColor(0.05f, 0.07f, 0.15f, 1);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    glColor3ub(240, 190, 60);
    gluTessBeginPolygon(t, NULL);
    contour(t, star, 5);
    gluTessEndPolygon(t);

    sheet(hill);
    hill[1][1][2] = hill[1][2][2] = hill[2][1][2] = hill[2][2][2] = 220;
    glEnable(GL_DEPTH_TEST);
    glEnable(GL_LIGHTING);
    glEnable(GL_LIGHT0);
    glEnable(GL_NORMALIZE);
    glEnable(GL_AUTO_NORMAL);
    glEnable(GL_COLOR_MATERIAL);
    glLightModeli(GL_LIGHT_MODEL_TWO_SIDE, GL_TRUE);
    glLightfv(GL_LIGHT0, GL_POSITION, light);
    glPushMatrix();
    glTranslatef(265, 0, 0);
    glRotatef(-40, 1, 0, 0);
    glRotatef(12, 0, 0, 1);
    glColor3ub(90, 160, 230);
    gluBeginSurface(n);
    gluNurbsSurface(n, 8, knots, 8, knots, 12, 3, &hill[0][0][0], 4, 4, GL_MAP2_VERTEX_3);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &border[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluBeginTrim(n);
    gluPwlCurve(n, 5, &window[0][0], 2, GLU_MAP1_TRIM_2);
    gluEndTrim(n);
    gluEndSurface(n);
    glPopMatrix();
    glDisable(GL_LIGHTING);
    gluDeleteNurbsRenderer(n);
    gluDeleteTess(t);
    pglSwapBuffers(hab, client);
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
    int wanted[] = { PGL_RGBA, PGL_DOUBLEBUFFER, PGL_DEPTH_SIZE, 16, 0 };
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    PVISUALCONFIG config;
    HMQ hmq;
    QMSG qmsg;
    RECTL r = { 0, 0, 2 * SIZE, SIZE };

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, (PSZ)"GluTest", window_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PSZ)"GluTest", (PSZ)"GLU", 0, NULLHANDLE, 1, &client);
    WinCalcFrameRect(frame, &r, FALSE);
    WinSetWindowPos(frame, HWND_TOP, 60, 80, r.xRight - r.xLeft, r.yTop - r.yBottom, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);

    config = pglChooseConfig(hab, wanted);
    context = config != NULL ? pglCreateContext(hab, config, 0, TRUE) : 0;
    if (context == 0) puts("skip gl_glu_test: no OpenGL here");
    else {
        pglMakeCurrent(hab, context, client);
        glMatrixMode(GL_PROJECTION);
        glOrtho(0, 2 * SIZE, 0, SIZE, -400, 400);
        glMatrixMode(GL_MODELVIEW);
        polygons();
        quadrics();
        nurbs();
        scene();
        puts(failures ? "gl_glu_test: FAILED" : "gl_glu_test: all checks passed");
    }
    fflush(stdout);
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    if (context != 0) {
        pglMakeCurrent(hab, 0, 0);
        pglDestroyContext(hab, context);
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    puts("gl_glu_test: closed");
    return failures != 0;
}
