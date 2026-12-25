#version 310 es
// SPDX-License-Identifier: Apache-2.0
// From the Vulkan Conformance Tests (README.md).
// Copyright (c) 2019 The Khronos Group Inc., The Android Open Source Project
layout(location = 0) out lowp vec4 o_color;
void main (void) { o_color = vec4(1.0, 0.0, 1.0, 1.0); }
