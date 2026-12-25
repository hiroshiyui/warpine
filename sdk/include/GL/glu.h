/* SPDX-License-Identifier: GPL-3.0-or-later */
/* glu.h - OpenGL's utility library (ADR-0217), by "The OpenGL Graphics
 * System Utility Library", version 1.3, as far as OPENGL.DLL has it: version
 * 1.1's calls and 1.2's tessellator. */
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

/* What the callbacks are for */
#define GLU_ERROR 100103
#define GLU_TESS_BEGIN 100100
#define GLU_BEGIN 100100
#define GLU_TESS_VERTEX 100101
#define GLU_VERTEX 100101
#define GLU_TESS_END 100102
#define GLU_END 100102
#define GLU_TESS_ERROR 100103
#define GLU_TESS_EDGE_FLAG 100104
#define GLU_EDGE_FLAG 100104
#define GLU_TESS_COMBINE 100105
#define GLU_TESS_BEGIN_DATA 100106
#define GLU_TESS_VERTEX_DATA 100107
#define GLU_TESS_END_DATA 100108
#define GLU_TESS_ERROR_DATA 100109
#define GLU_TESS_EDGE_FLAG_DATA 100110
#define GLU_TESS_COMBINE_DATA 100111

/* gluNextContour */
#define GLU_CW 100120
#define GLU_CCW 100121
#define GLU_INTERIOR 100122
#define GLU_EXTERIOR 100123
#define GLU_UNKNOWN 100124

/* gluTessProperty, and the winding rules */
#define GLU_TESS_WINDING_RULE 100140
#define GLU_TESS_BOUNDARY_ONLY 100141
#define GLU_TESS_TOLERANCE 100142
#define GLU_TESS_WINDING_ODD 100130
#define GLU_TESS_WINDING_NONZERO 100131
#define GLU_TESS_WINDING_POSITIVE 100132
#define GLU_TESS_WINDING_NEGATIVE 100133
#define GLU_TESS_WINDING_ABS_GEQ_TWO 100134
#define GLU_TESS_MAX_COORD 1.0e150

#define GLU_TESS_ERROR1 100151
#define GLU_TESS_ERROR2 100152
#define GLU_TESS_ERROR3 100153
#define GLU_TESS_ERROR4 100154
#define GLU_TESS_ERROR5 100155
#define GLU_TESS_ERROR6 100156
#define GLU_TESS_ERROR7 100157
#define GLU_TESS_ERROR8 100158
#define GLU_TESS_MISSING_BEGIN_POLYGON GLU_TESS_ERROR1
#define GLU_TESS_MISSING_BEGIN_CONTOUR GLU_TESS_ERROR2
#define GLU_TESS_MISSING_END_POLYGON GLU_TESS_ERROR3
#define GLU_TESS_MISSING_END_CONTOUR GLU_TESS_ERROR4
#define GLU_TESS_COORD_TOO_LARGE GLU_TESS_ERROR5
#define GLU_TESS_NEED_COMBINE_CALLBACK GLU_TESS_ERROR6

/* gluNurbsProperty, and its values */
#define GLU_AUTO_LOAD_MATRIX 100200
#define GLU_CULLING 100201
#define GLU_PARAMETRIC_TOLERANCE 100202
#define GLU_SAMPLING_TOLERANCE 100203
#define GLU_DISPLAY_MODE 100204
#define GLU_SAMPLING_METHOD 100205
#define GLU_U_STEP 100206
#define GLU_V_STEP 100207
#define GLU_PATH_LENGTH 100215
#define GLU_PARAMETRIC_ERROR 100216
#define GLU_DOMAIN_DISTANCE 100217
#define GLU_OUTLINE_POLYGON 100240
#define GLU_OUTLINE_PATCH 100241

/* The types of trimming curves */
#define GLU_MAP1_TRIM_2 100210
#define GLU_MAP1_TRIM_3 100211

/* The first and the last of the NURBS errors; gluErrorString tells what
 * each is. */
#define GLU_NURBS_ERROR1 100251
#define GLU_NURBS_ERROR37 100287

typedef struct GLUquadric GLUquadric;
typedef struct GLUtesselator GLUtesselator;
typedef struct GLUtesselator GLUtesselatorObj;
typedef struct GLUtesselator GLUtriangulatorObj;
typedef struct GLUnurbs GLUnurbs;
typedef struct GLUnurbs GLUnurbsObj;
/* Any callback: a procedure with the arguments its kind has, cast. */
typedef GLvoid (APIENTRY *_GLUfuncptr)(void);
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
void APIENTRY gluQuadricCallback(GLUquadric *quad, GLenum which, _GLUfuncptr CallBackFunc);

GLUtesselator *APIENTRY gluNewTess(void);
void APIENTRY gluDeleteTess(GLUtesselator *tess);
void APIENTRY gluTessCallback(GLUtesselator *tess, GLenum which, _GLUfuncptr CallBackFunc);
void APIENTRY gluTessProperty(GLUtesselator *tess, GLenum which, GLdouble data);
void APIENTRY gluGetTessProperty(GLUtesselator *tess, GLenum which, GLdouble *data);
void APIENTRY gluTessNormal(GLUtesselator *tess, GLdouble valueX, GLdouble valueY, GLdouble valueZ);
void APIENTRY gluTessBeginPolygon(GLUtesselator *tess, GLvoid *data);
void APIENTRY gluTessBeginContour(GLUtesselator *tess);
void APIENTRY gluTessVertex(GLUtesselator *tess, GLdouble *location, GLvoid *data);
void APIENTRY gluTessEndContour(GLUtesselator *tess);
void APIENTRY gluTessEndPolygon(GLUtesselator *tess);
/* Version 1.1's names for the same. */
void APIENTRY gluBeginPolygon(GLUtesselator *tess);
void APIENTRY gluNextContour(GLUtesselator *tess, GLenum type);
void APIENTRY gluEndPolygon(GLUtesselator *tess);

GLUnurbs *APIENTRY gluNewNurbsRenderer(void);
void APIENTRY gluDeleteNurbsRenderer(GLUnurbs *nurb);
void APIENTRY gluNurbsCallback(GLUnurbs *nurb, GLenum which, _GLUfuncptr CallBackFunc);
void APIENTRY gluNurbsProperty(GLUnurbs *nurb, GLenum property, GLfloat value);
void APIENTRY gluGetNurbsProperty(GLUnurbs *nurb, GLenum property, GLfloat *data);
void APIENTRY gluLoadSamplingMatrices(GLUnurbs *nurb, const GLfloat *model, const GLfloat *perspective, const GLint *view);
void APIENTRY gluBeginCurve(GLUnurbs *nurb);
void APIENTRY gluEndCurve(GLUnurbs *nurb);
void APIENTRY gluNurbsCurve(GLUnurbs *nurb, GLint knotCount, GLfloat *knots, GLint stride, GLfloat *control, GLint order, GLenum type);
void APIENTRY gluBeginSurface(GLUnurbs *nurb);
void APIENTRY gluEndSurface(GLUnurbs *nurb);
void APIENTRY gluNurbsSurface(GLUnurbs *nurb, GLint sKnotCount, GLfloat *sKnots, GLint tKnotCount, GLfloat *tKnots, GLint sStride,
                              GLint tStride, GLfloat *control, GLint sOrder, GLint tOrder, GLenum type);
void APIENTRY gluBeginTrim(GLUnurbs *nurb);
void APIENTRY gluEndTrim(GLUnurbs *nurb);
void APIENTRY gluPwlCurve(GLUnurbs *nurb, GLint count, GLfloat *data, GLint stride, GLenum type);

#ifdef __cplusplus
}
#endif

#endif /* __glu_h__ */
