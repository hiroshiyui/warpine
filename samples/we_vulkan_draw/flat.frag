#version 450
// One colour, from the push constants.
layout(push_constant) uniform Push { vec4 colour; };
layout(location = 0) out vec4 pel;
void main() { pel = colour; }
