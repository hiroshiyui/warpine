/* SPDX-License-Identifier: GPL-3.0-or-later */
/* glu.h - OpenGL's utility library (ADR-0217), by "The OpenGL Graphics
 * System Utility Library", version 1.3. Its polygon tessellators and NURBS
 * are not there yet. */
#ifndef __glu_h__
#define __glu_h__

#include <GL/gl.h>

#ifdef __cplusplus
extern "C" {
#endif

#define GLU_VERSION_1_1 1
#define GLU_VERSION_1_2 1

#define GLU_FALSE 0
#define GLU_TRUE 1

#define GLU_VERSION 100800
#define GLU_EXTENSIONS 100801

#define GLU_INVALID_ENUM 100900
#define GLU_INVALID_VALUE 100901
#define GLU_OUT_OF_MEMORY 100902
#define GLU_INCOMPATIBLE_GL_VERSION 100903

/* gluQuadricDrawStyle, -Normals and -Orientation */
#define GLU_POINT 100010
#define GLU_LINE 100011
#define GLU_FILL 100012
#define GLU_SILHOUETTE 100013
#define GLU_SMOOTH 100000
#define GLU_FLAT 100001
#define GLU_NONE 100002
#define GLU_OUTSIDE 100020
#define GLU_INSIDE 100021

typedef struct GLUquadric GLUquadric;
typedef struct GLUquadric GLUquadricObj;

const GLubyte *APIENTRY gluErrorString(GLenum error);
const GLubyte *APIENTRY gluGetString(GLenum name);

void APIENTRY gluLookAt(GLdouble eyeX, GLdouble eyeY, GLdouble eyeZ, GLdouble centerX, GLdouble centerY, GLdouble centerZ,
                        GLdouble upX, GLdouble upY, GLdouble upZ);
void APIENTRY gluOrtho2D(GLdouble left, GLdouble right, GLdouble bottom, GLdouble top);
void APIENTRY gluPerspective(GLdouble fovy, GLdouble aspect, GLdouble zNear, GLdouble zFar);
void APIENTRY gluPickMatrix(GLdouble x, GLdouble y, GLdouble delX, GLdouble delY, GLint *viewport);
GLint APIENTRY gluProject(GLdouble objX, GLdouble objY, GLdouble objZ, const GLdouble *model, const GLdouble *proj, const GLint *view,
                          GLdouble *winX, GLdouble *winY, GLdouble *winZ);
GLint APIENTRY gluUnProject(GLdouble winX, GLdouble winY, GLdouble winZ, const GLdouble *model, const GLdouble *proj, const GLint *view,
                            GLdouble *objX, GLdouble *objY, GLdouble *objZ);

GLint APIENTRY gluScaleImage(GLenum format, GLsizei wIn, GLsizei hIn, GLenum typeIn, const void *dataIn, GLsizei wOut, GLsizei hOut,
                             GLenum typeOut, GLvoid *dataOut);
GLint APIENTRY gluBuild1DMipmaps(GLenum target, GLint component, GLsizei width, GLenum format, GLenum type, const void *data);
GLint APIENTRY gluBuild2DMipmaps(GLenum target, GLint component, GLsizei width, GLsizei height, GLenum format, GLenum type,
                                 const void *data);

GLUquadric *APIENTRY gluNewQuadric(void);
void APIENTRY gluDeleteQuadric(GLUquadric *quad);
void APIENTRY gluQuadricDrawStyle(GLUquadric *quad, GLenum draw);
void APIENTRY gluQuadricNormals(GLUquadric *quad, GLenum normal);
void APIENTRY gluQuadricOrientation(GLUquadric *quad, GLenum orientation);
void APIENTRY gluQuadricTexture(GLUquadric *quad, GLboolean texture);
void APIENTRY gluSphere(GLUquadric *quad, GLdouble radius, GLint slices, GLint stacks);
void APIENTRY gluCylinder(GLUquadric *quad, GLdouble base, GLdouble top, GLdouble height, GLint slices, GLint stacks);
void APIENTRY gluDisk(GLUquadric *quad, GLdouble inner, GLdouble outer, GLint slices, GLint loops);
void APIENTRY gluPartialDisk(GLUquadric *quad, GLdouble inner, GLdouble outer, GLint slices, GLint loops, GLdouble start, GLdouble sweep);

#ifdef __cplusplus
}
#endif

#endif /* __glu_h__ */
