#version 450
// SPDX-License-Identifier: GPL-3.0-or-later
layout(location = 0) in vec4 lit;
layout(location = 0) out vec4 colour;
void main() { colour = lit; }
