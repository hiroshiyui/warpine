/* SPDX-License-Identifier: GPL-3.0-or-later */
/* material.h - the scene's colours and its light, for C and for shaders:
 * all three renderers work with these numbers. */

/* Where the light is (a direction as the eye sees it, of length 1), and
 * halfway between it and the eye. */
#define LIGHT 0.36, 0.48, 0.8
#define HALFWAY 0.1897367, 0.2529822, 0.9486833
/* The teapot: what it shows without light, with it, and where it shines. */
#define AMBIENT 0.16, 0.10, 0.07
#define DIFFUSE 0.78, 0.42, 0.24
#define SPECULAR 0.65, 0.60, 0.55
#define SHININESS 40.0
#define BACKGROUND 0.05, 0.07, 0.16
