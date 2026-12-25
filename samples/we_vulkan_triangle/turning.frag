#version 450
layout(location = 0) in vec3 colour;
layout(location = 0) out vec4 pel;
void main() { pel = vec4(colour, 1.0); }
