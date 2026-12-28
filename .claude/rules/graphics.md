---
paths:
  - "src/gpu/**"
  - "src/loader/vulkan*.rs"
  - "src/loader/opengl*.rs"
  - "src/loader/egl*.rs"
  - "src/loader/gles*.rs"
  - "src/bin/gen_vulkan*"
  - "src/bin/gen_gl*"
  - "samples/we_vulkan*/**"
  - "samples/*gl*/**"
---

# Vulkan and OpenGL

- **Vulkan** (ADR-0217, `src/gpu/`, `loader/vulkan*.rs`): WE programs' calls run in a graphics process of the program's own, the only kind that loads a driver.
  A call is a `VULKAN` line in `os2api.def`, then `gen_vulkan write` (after `./vendor/setup_vulkan_headers.sh`).
  A sample's shaders become its committed `shaders.h` by `tools/shaders.sh SAMPLE`.
  - **OpenGL 1.1** (`src/gpu/gl/`, `loader/opengl*.rs`), for both widths, in the same process:
    tables and `sdk/include/GL/gl.h` by `gen_gl write` (after `./vendor/setup_opengl_registry.sh`); a pointer's length is a rule in `gpu/gl/sizes.rs`, used on both sides.
  - **OpenGL ES with EGL** (`src/gpu/gles/`, `loader/egl*.rs`, `loader/gles*.rs`), WE only: the same generator and process, rules in `gpu/gles/sizes.rs`.
    `lx-link` tells names OpenGL has too apart by the module (`GLESV2.glClear`, `GL_LINK_NAME`).
