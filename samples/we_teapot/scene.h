/* SPDX-License-Identifier: GPL-3.0-or-later */
/* scene.h - what the renderers share: one mesh, one view of it, one light. */
#include "material.h"

struct vertex { float position[3], normal[3]; };

/* Every patch is a grid of SIDE x SIDE squares. */
#define SIDE 16
#define PATCHES (6 * 4 + 4 * 2)
#define VERTICES (PATCHES * (SIDE + 1) * (SIDE + 1))
#define INDICES (PATCHES * SIDE * SIDE * 6)
extern struct vertex vertices[VERTICES];
extern unsigned short indices[INDICES];

/* Matrices as OpenGL has them, column after column. */
struct view {
    float model_view[16], projection[16];
    int width, height;
};

void make_mesh(void);
/* The teapot turned about its axis and tilted, in a window of this size. */
void look(struct view *view, float turned, float tilted, int width, int height);
void multiply(float out[16], const float a[16], const float b[16]);

/* A renderer. `start` answers 0 where there is no such driver, and -1 when
 * something failed; what the driver calls itself is in `driver` then. `draw`
 * answers whether the picture is in the window. */
struct renderer {
    const char *name;
    int (*start)(HAB hab, HWND window);
    int (*draw)(const struct view *view);
    void (*stop)(void);
};
extern const struct renderer opengl, opengl_es, vulkan;
extern char driver[128];
