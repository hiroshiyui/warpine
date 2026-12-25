# Chosen cases of Khronos' Vulkan conformance tests

These are 54 cases of the [Vulkan Conformance Tests](https://github.com/KhronosGroup/VK-GL-CTS) (tag `vulkan-cts-1.4.7.2`, commit `bd3cef040530c66b56a7ad0dbb4d853e44588d5b`), written again in C for a WE program. They are Khronos' and their contributors' work under the Apache License 2.0 ([`LICENSE-APACHE.txt`](LICENSE-APACHE.txt)), and so are the files here.

What was taken, below `external/vulkancts/`:

- `modules/vulkan/compute/vktComputeBasicComputeShaderTests.cpp`: most of `dEQP-VK.compute.pipeline.basic` and `device_group.dispatch_base`;
- `modules/vulkan/draw/vktDrawSimpleTest.cpp`, `vktDrawBaseClass.cpp` and the shaders in `data/vulkan/draw/`: `dEQP-VK.draw.*.simple_draw`, with a render pass, without one, and from secondary command buffers;
- `modules/vulkan/api/vktApiSmokeTests.cpp`: `dEQP-VK.api.smoke.triangle`.

What was changed:

- the originals write each case's sizes into the text of its shader; here they are specialisation constants, so that one shader serves all cases of its kind;
- pictures are compared pel by pel, where a pel may be that of one of its eight neighbours; the originals' `simple_draw` compares more loosely (`fuzzyCompare`), `triangle` in about this way;
- the frame of the test suite (its logs, allocators, shader objects, other queues) is gone.

Passing these is **not** a claim of conformance: only the whole suite, run by Khronos' rules, could be that.
