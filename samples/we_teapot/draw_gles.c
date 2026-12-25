/* SPDX-License-Identifier: GPL-3.0-or-later */
/* draw_gles.c - the teapot by OpenGL ES 2.0 and EGL: two shaders that do
 * what OpenGL 1.1's lighting does, and buffers. */
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <EGL/egl.h>
#include <GLES2/gl2.h>
#include "scene.h"

#define TEXT(...) TEXT_OF(__VA_ARGS__)
#define TEXT_OF(...) #__VA_ARGS__

enum { POSITION, NORMAL };

static EGLDisplay display;
static EGLSurface surface;
static EGLContext context;
static GLint model_view, projection;

static const char vertex_shader[] =
    "attribute vec3 position, normal;\n"
    "uniform mat4 model_view, projection;\n"
    "varying lowp vec4 lit;\n"
    "void main() {\n"
    "    vec3 n = mat3(model_view) * normal;\n"
    "    float d = max(dot(n, vec3(" TEXT(LIGHT) ")), 0.0);\n"
    "    float s = d > 0.0 ? pow(max(dot(n, vec3(" TEXT(HALFWAY) ")), 0.0), " TEXT(SHININESS) ") : 0.0;\n"
    "    lit = vec4(min(vec3(" TEXT(AMBIENT) ") + d * vec3(" TEXT(DIFFUSE) ") + s * vec3(" TEXT(SPECULAR) "), 1.0), 1.0);\n"
    "    gl_Position = projection * (model_view * vec4(position, 1.0));\n"
    "}\n";
static const char fragment_shader[] =
    "varying lowp vec4 lit;\n"
    "void main() { gl_FragColor = lit; }\n";

static void stop(void)
{
    /* All that was made goes with the display connection. */
    if (display) {
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        eglTerminate(display);
    }
    display = EGL_NO_DISPLAY;
}

static GLuint shader(GLenum kind, const char *text)
{
    GLuint s = glCreateShader(kind);
    GLint ok = 0;
    char log[256] = "";
    glShaderSource(s, 1, &text, NULL);
    glCompileShader(s);
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        glGetShaderInfoLog(s, sizeof log, NULL, log);
        printf("     a shader: %s\n", log);
    }
    return s;
}

static int start(HAB hab, HWND window)
{
    static const EGLint wanted[] = { EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
        EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_DEPTH_SIZE, 16, EGL_NONE };
    static const EGLint two[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
    static const GLfloat night[] = { BACKGROUND };
    EGLConfig config;
    GLuint program, buffers[2];
    EGLint n = 0;

    (void)hab;
    display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (!eglInitialize(display, NULL, NULL)) { display = EGL_NO_DISPLAY; return 0; }
    if (!eglChooseConfig(display, wanted, &config, 1, &n) || n < 1) return -1;
    surface = eglCreateWindowSurface(display, config, window, NULL);
    context = eglCreateContext(display, config, EGL_NO_CONTEXT, two);
    if (surface == EGL_NO_SURFACE || context == EGL_NO_CONTEXT || !eglMakeCurrent(display, surface, surface, context)) return -1;
    snprintf(driver, sizeof driver, "%s on %s", (const char *)glGetString(GL_VERSION), (const char *)glGetString(GL_RENDERER));

    program = glCreateProgram();
    glAttachShader(program, shader(GL_VERTEX_SHADER, vertex_shader));
    glAttachShader(program, shader(GL_FRAGMENT_SHADER, fragment_shader));
    glBindAttribLocation(program, POSITION, "position");
    glBindAttribLocation(program, NORMAL, "normal");
    glLinkProgram(program);
    glUseProgram(program);
    model_view = glGetUniformLocation(program, "model_view");
    projection = glGetUniformLocation(program, "projection");

    glGenBuffers(2, buffers);
    glBindBuffer(GL_ARRAY_BUFFER, buffers[0]);
    glBufferData(GL_ARRAY_BUFFER, sizeof vertices, vertices, GL_STATIC_DRAW);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, buffers[1]);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, sizeof indices, indices, GL_STATIC_DRAW);
    glVertexAttribPointer(POSITION, 3, GL_FLOAT, GL_FALSE, sizeof(struct vertex), (void *)offsetof(struct vertex, position));
    glVertexAttribPointer(NORMAL, 3, GL_FLOAT, GL_FALSE, sizeof(struct vertex), (void *)offsetof(struct vertex, normal));
    glEnableVertexAttribArray(POSITION);
    glEnableVertexAttribArray(NORMAL);
    glClearColor(night[0], night[1], night[2], 1);
    glEnable(GL_DEPTH_TEST);
    return glGetError() == GL_NO_ERROR ? 1 : -1;
}

static int draw(const struct view *view)
{
    glViewport(0, 0, view->width, view->height);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    glUniformMatrix4fv(model_view, 1, GL_FALSE, view->model_view);
    glUniformMatrix4fv(projection, 1, GL_FALSE, view->projection);
    glDrawElements(GL_TRIANGLES, INDICES, GL_UNSIGNED_SHORT, 0);
    return glGetError() == GL_NO_ERROR && eglSwapBuffers(display, surface);
}

const struct renderer opengl_es = { "OpenGL ES", start, draw, stop };
