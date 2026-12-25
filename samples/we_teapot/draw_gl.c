/* SPDX-License-Identifier: GPL-3.0-or-later */
/* draw_gl.c - the teapot by OpenGL 1.1 and PGL: OpenGL's own matrices and
 * lighting, and a display list. */
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <GL/gl.h>
#include <GL/pgl.h>
#include "scene.h"

static HAB anchor;
static HWND client;
static HGC context;
static GLuint list;

static void stop(void)
{
    if (context) {
        pglMakeCurrent(anchor, 0, 0);
        pglDestroyContext(anchor, context);
    }
    context = 0;
}

static int start(HAB hab, HWND window)
{
    static int wanted[] = { PGL_RGBA, PGL_DOUBLEBUFFER, PGL_DEPTH_SIZE, 16, 0 };
    static const GLfloat light[] = { LIGHT, 0 }, white[] = { 1, 1, 1, 1 }, black[] = { 0, 0, 0, 1 };
    static const GLfloat ambient[] = { AMBIENT, 1 }, diffuse[] = { DIFFUSE, 1 }, specular[] = { SPECULAR, 1 }, night[] = { BACKGROUND };
    PVISUALCONFIG config;

    anchor = hab;
    client = window;
    if (!pglQueryCapability(hab) || (config = pglChooseConfig(hab, wanted)) == NULL) return 0;
    context = pglCreateContext(hab, config, 0, TRUE);
    if (!context || !pglMakeCurrent(hab, context, window)) return -1;
    snprintf(driver, sizeof driver, "OpenGL %s on %s", (const char *)glGetString(GL_VERSION), (const char *)glGetString(GL_RENDERER));

    glClearColor(night[0], night[1], night[2], 1);
    glEnable(GL_DEPTH_TEST);
    glEnable(GL_LIGHTING);
    glEnable(GL_LIGHT0);
    /* The scene's light only, and none that is there anyway. */
    glLightModelfv(GL_LIGHT_MODEL_AMBIENT, black);
    glLightfv(GL_LIGHT0, GL_AMBIENT, white);
    glLightfv(GL_LIGHT0, GL_DIFFUSE, white);
    glLightfv(GL_LIGHT0, GL_SPECULAR, white);
    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
    glLightfv(GL_LIGHT0, GL_POSITION, light);
    glMaterialfv(GL_FRONT, GL_AMBIENT, ambient);
    glMaterialfv(GL_FRONT, GL_DIFFUSE, diffuse);
    glMaterialfv(GL_FRONT, GL_SPECULAR, specular);
    glMaterialf(GL_FRONT, GL_SHININESS, SHININESS);

    glEnableClientState(GL_VERTEX_ARRAY);
    glEnableClientState(GL_NORMAL_ARRAY);
    glVertexPointer(3, GL_FLOAT, sizeof(struct vertex), vertices[0].position);
    glNormalPointer(GL_FLOAT, sizeof(struct vertex), vertices[0].normal);
    list = glGenLists(1);
    glNewList(list, GL_COMPILE);
    glDrawElements(GL_TRIANGLES, INDICES, GL_UNSIGNED_SHORT, indices);
    glEndList();
    return glGetError() == GL_NO_ERROR ? 1 : -1;
}

static int draw(const struct view *view)
{
    glViewport(0, 0, view->width, view->height);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    glMatrixMode(GL_PROJECTION);
    glLoadMatrixf(view->projection);
    glMatrixMode(GL_MODELVIEW);
    glLoadMatrixf(view->model_view);
    glCallList(list);
    pglSwapBuffers(anchor, client);
    /* (With no process behind it, OpenGL has no version any more.) */
    return glGetError() == GL_NO_ERROR && glGetString(GL_VERSION) != NULL;
}

const struct renderer opengl = { "OpenGL", start, draw, stop };
