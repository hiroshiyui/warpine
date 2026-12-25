#version 430
// SPDX-License-Identifier: Apache-2.0
// From the Vulkan Conformance Tests (README.md).
// Copyright (c) 2019 The Khronos Group Inc., The Android Open Source Project
layout(location = 0) in vec4 in_color;
layout(location = 0) out vec4 out_color;
void main()
{
  out_color = in_color;
}
