#version 450
// A triangle with a red, a green and a blue corner, turned about the upright
// axis and seen from in front of it.
layout(push_constant) uniform Push { float angle, across; };
layout(location = 0) out vec3 colour;
void main()
{
    const vec2 corners[3] = { vec2(0.0, -0.75), vec2(0.7, 0.55), vec2(-0.7, 0.55) };
    vec2 at = corners[gl_VertexIndex];
    float away = 3.0 + at.x * sin(angle);
    gl_Position = vec4(at.x * cos(angle) * 2.6 * across, at.y * 2.6, away - 2.0, away);
    colour = vec3(gl_VertexIndex == 0, gl_VertexIndex == 1, gl_VertexIndex == 2);
}
