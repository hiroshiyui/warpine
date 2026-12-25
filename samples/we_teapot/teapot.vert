#version 450
// SPDX-License-Identifier: GPL-3.0-or-later
// teapot.vert - what OpenGL 1.1's lighting does, for one light far away.
#extension GL_GOOGLE_include_directive : require
#include "material.h"
layout(push_constant) uniform View { mat4 model_view, projection; };
layout(location = 0) in vec3 position;
layout(location = 1) in vec3 normal;
layout(location = 0) out vec4 lit;
void main()
{
    vec3 n = mat3(model_view) * normal;
    float d = max(dot(n, vec3(LIGHT)), 0.0);
    float s = d > 0.0 ? pow(max(dot(n, vec3(HALFWAY)), 0.0), SHININESS) : 0.0;
    lit = vec4(min(vec3(AMBIENT) + d * vec3(DIFFUSE) + s * vec3(SPECULAR), 1.0), 1.0);
    gl_Position = projection * (model_view * vec4(position, 1.0));
    // Vulkan's y goes down, and its depth from 0, not from -w.
    gl_Position.y = -gl_Position.y;
    gl_Position.z = (gl_Position.z + gl_Position.w) / 2.0;
}
