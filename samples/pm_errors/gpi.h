/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi.h - what the parts of pm_errors that draw with GPI share. */
#ifndef GPI_H
#define GPI_H
#include "pm_errors.h"

#define BAD_HPS  ((HPS)BAD)
#define BAD_HDC  ((HDC)BAD)
#define BAD_HRGN ((HRGN)BAD)
#define BAD_HBM  ((HBITMAP)BAD)
#define BAD_HMF  ((HMF)BAD)
#define BAD_HPAL ((HPAL)BAD)
/* A local identifier past the 254 a program has, and one it never set. */
#define NO_LCID     300
#define UNUSED_LCID 77
/* No memory, where NULL says something. */
#define NO_MEMORY ((PVOID)0xE0000000UL)
#ifdef __LP64__
/* A pointer to no memory fails every WE call alike, before the call is made;
   NULL reaches the call. */
#undef NOWHERE
#define NOWHERE NULL
#endif

/* A space on a memory device context with a bitmap of 32 x 32 pels. */
extern HDC memory;
extern HPS hps;
extern HBITMAP canvas;
/* A micro space on another one. */
extern HPS micro;
extern POINTL origin, some_points[8];

HBITMAP a_bitmap(LONG cx, LONG cy);
HRGN a_region(void);
/* A metafile of one line. */
HMF a_metafile(void);
/* A path of a triangle, defined; an open area or path given up. */
void a_path(void);
void no_brackets(void);

void gpi_spaces(void);
void gpi_bitmaps(void);
void gpi_colors(void);
void gpi_attributes(void);
void gpi_figures(void);
void gpi_text(void);
void gpi_regions(void);
void gpi_segments(void);
void gpi_transforms(void);
void gpi_metafiles(void);

#endif
