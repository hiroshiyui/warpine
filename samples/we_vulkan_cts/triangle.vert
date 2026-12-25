#version 310 es
// SPDX-License-Identifier: Apache-2.0
// From the Vulkan Conformance Tests (README.md).
// Copyright (c) 2019 The Khronos Group Inc., The Android Open Source Project
layout(location = 0) in highp vec4 a_position;
void main (void) { gl_Position = a_position; }
