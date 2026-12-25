/* SPDX-License-Identifier: GPL-3.0-or-later */
/* scene.c - the teapot's mesh from its Bezier patches, and the matrices. */
#include <os2.h>
#include <math.h>
#include <string.h>
#include "scene.h"
#include "teapot_data.h"

struct vertex vertices[VERTICES];
unsigned short indices[INDICES];
char driver[128];

/* The four cubic Bernstein polynomials at t, or their slopes. */
static void weights(float t, float w[4], float slope[4])
{
    float s = 1 - t;
    w[0] = s * s * s; w[1] = 3 * t * s * s; w[2] = 3 * t * t * s; w[3] = t * t * t;
    slope[0] = -3 * s * s; slope[1] = 3 * s * (s - 2 * t); slope[2] = 3 * t * (2 * s - t); slope[3] = 3 * t * t;
}

/* A patch at (u, v), and there the direction of its outside; 0 where the
 * patch comes to a point and has none. */
static int patch_at(const unsigned char *patch, float u, float v, struct vertex *out)
{
    float a[4], da[4], b[4], db[4], along[3] = { 0 }, across[3] = { 0 }, *n = out->normal, length;
    int i, j, k;

    weights(u, a, da);
    weights(v, b, db);
    memset(out, 0, sizeof *out);
    for (i = 0; i < 4; i++)
        for (j = 0; j < 4; j++)
            for (k = 0; k < 3; k++) {
                float p = teapot_points[patch[i * 4 + j]][k];
                out->position[k] += a[i] * b[j] * p;
                along[k] += da[i] * b[j] * p;
                across[k] += a[i] * db[j] * p;
            }
    n[0] = across[1] * along[2] - across[2] * along[1];
    n[1] = across[2] * along[0] - across[0] * along[2];
    n[2] = across[0] * along[1] - across[1] * along[0];
    length = sqrtf(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]);
    if (length < 1e-4f) return 0;
    for (k = 0; k < 3; k++) n[k] /= length;
    return 1;
}

/* Turned by `quarters` about the axis, or mirrored in y. */
static void place(float p[3], int quarters, int mirrored)
{
    float x = p[0], y = p[1];
    if (mirrored) p[1] = -y;
    if (quarters == 1) { p[0] = -y; p[1] = x; }
    if (quarters == 2) { p[0] = -x; p[1] = -y; }
    if (quarters == 3) { p[0] = y; p[1] = -x; }
}

void make_mesh(void)
{
    struct vertex *to = vertices, near;
    unsigned short *index = indices;
    int patch, copy, i, j;

    for (patch = 0; patch < TEAPOT_PATCHES; patch++) {
        int turns = patch < TEAPOT_QUARTERS;
        for (copy = 0; copy < (turns ? 4 : 2); copy++) {
            int first = (int)(to - vertices);
            for (i = 0; i <= SIDE; i++)
                for (j = 0; j <= SIDE; j++, to++) {
                    float u = (float)i / SIDE, v = (float)j / SIDE;
                    if (!patch_at(teapot_patches[patch], u, v, to)) {
                        /* The top and the middle of the bottom: as just beside it. */
                        patch_at(teapot_patches[patch], u + (u < 0.5f ? 0.01f : -0.01f), v + (v < 0.5f ? 0.01f : -0.01f), &near);
                        memcpy(to->normal, near.normal, sizeof to->normal);
                    }
                    place(to->position, turns ? copy : 0, !turns && copy);
                    place(to->normal, turns ? copy : 0, !turns && copy);
                }
            for (i = 0; i < SIDE; i++)
                for (j = 0; j < SIDE; j++) {
                    unsigned short at = (unsigned short)(first + i * (SIDE + 1) + j), below = (unsigned short)(at + SIDE + 1);
                    *index++ = at; *index++ = below; *index++ = at + 1;
                    *index++ = at + 1; *index++ = below; *index++ = below + 1;
                }
        }
    }
}

void multiply(float out[16], const float a[16], const float b[16])
{
    int column, row, k;
    for (column = 0; column < 4; column++)
        for (row = 0; row < 4; row++)
            for (out[column * 4 + row] = 0, k = 0; k < 4; k++) out[column * 4 + row] += a[k * 4 + row] * b[column * 4 + k];
}

void look(struct view *view, float turned, float tilted, int width, int height)
{
    /* The eye's distance, the middle of the teapot, and how wide it sees. */
    const float away = 9.0f, middle = 1.45f, narrow = 2.75f, front = 4, back = 16;
    float c = cosf(turned), s = sinf(turned), ct = cosf(tilted), st = sinf(tilted), *m = view->model_view, *p = view->projection;
    float aspect = (float)width / (float)height, fit = aspect < 1.25f ? aspect / 1.25f : 1;

    /* Its axis up, turned about it, then tilted towards the eye. */
    memset(view, 0, sizeof *view);
    m[0] = c;  m[1] = st * s;  m[2] = -ct * s;
    m[4] = -s; m[5] = st * c;  m[6] = -ct * c;
    m[9] = ct; m[10] = st;
    m[13] = -ct * middle; m[14] = -st * middle - away;
    m[15] = 1;
    p[0] = narrow * fit / aspect;
    p[5] = narrow * fit;
    p[10] = (back + front) / (front - back);
    p[11] = -1;
    p[14] = 2 * back * front / (front - back);
    view->width = width;
    view->height = height;
}
