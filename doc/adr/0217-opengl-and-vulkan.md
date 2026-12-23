# ADR-0217: OpenGL and Vulkan through a GPU process

- **Status:** Accepted (2026-12-24); not built yet
- **Date:** 2026-12-21
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0161 (the desktop server's GPU composition), ADR-0124 (seccomp roles), ADR-0111 (Landlock), ADR-0211 (application permissions), ADR-0123 (ordinals)
- **Sources:**
  - Khronos' [Vulkan specification](https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html) and its [loader interface](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderInterfaceArchitecture.md);
  - the [OpenGL 1.5 specification](https://registry.khronos.org/OpenGL/specs/gl/glspec15.pdf);
  - Open Watcom's `OPENGL` import library (its ordinals, already charted);
  - as designs to learn from, their structure only: Mesa's [Venus](https://docs.mesa3d.org/drivers/venus.html) and [virglrenderer](https://gitlab.freedesktop.org/virgl/virglrenderer), which carry a virtual machine's Vulkan and OpenGL to the host as a command stream.

  Own design otherwise.

## Context

The maintainer asked on 2026-12-21 for Vulkan as a modern graphics API alongside OpenGL. Neither exists yet: `doc/TODOs.md` holds *OpenGL / PGL* as blocked (🚧), and the README says there is no OpenGL.

- **OpenGL:** OS/2 had OpenGL 1.x with PGL, its PM binding (contexts, `pglSwapBuffers`).
- **Vulkan:** OS/2 never had it. Its API is a public Khronos specification, but the part binding it to a window (its WSI) has no OS/2 form.

Three things shape the design:
- **Security:** a GPU driver is large, privileged code. Arguments a guest chooses should not reach it inside the process that runs the guest, since that process holds the guest's memory and the KVM file descriptors.
- **Memory:** Vulkan maps device memory into the program, and passes many pointers and 64-bit handles inside structures.
- **Presentation:** what a program renders must reach every compositor path (in process and the desktop server, CPU and GPU).

The design is the one virtual machines use (Venus, virglrenderer): the guest's calls become a command stream, and a separate host process runs them on the real driver.

## Decision

1. **A GPU process per session** (`warpine --gpu-server`, started on first use like the bus):
   - it alone opens the GPU's render node, which goes into its own Landlock policy;
   - it has a seccomp role of its own (`Gpu`, ADR-0124);
   - it runs the host's Vulkan, and OpenGL through EGL without a window system;
   - a guest's process sends it commands over a shared-memory ring and a socket in the services directory, and never loads a GPU driver itself.

   A crash or hang of the driver ends the GPU process, not the guest: the guest's calls return `VK_ERROR_DEVICE_LOST` (or GL's context loss), and the next context starts a new GPU process.

2. **Vulkan as a built-in module, `VULKAN`,** for WE programs first:
   - Programs link `vk*` by name through `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`. There are no public ordinals, so Warpine's own are marked as such (ADR-0123).
   - The module serialises each call's structures, `pNext` chains included, for an allow-list of structures and extensions it knows. It refuses the rest: an unknown `sType` is `VK_ERROR_EXTENSION_NOT_PRESENT` or a skipped chain entry, as the specification allows.
   - The version offered is the host's, capped at Vulkan 1.3 and at the allow-list.
   - 32-bit programs come later, if asked: their structures need the WE boundary's conversion in reverse.

3. **The window binding is Warpine's own extension, with the standard swapchain:**
   - `VK_WRP_pm_surface` (`vkCreatePMSurfaceWRP(instance, hwnd, …)`), beside `VK_KHR_surface` and `VK_KHR_swapchain`;
   - the swapchain's images live in the GPU process;
   - presenting one copies it into the window's surface, so every compositor path shows it unchanged (ADR-0195's rule);
   - zero-copy presentation, a dma-buf to the desktop server's GPU path, is a later stage.

   The extension's name and prefix are unregistered with Khronos, so they are Warpine's own (unverified).

4. **Device memory reaches the guest by copies first.**
   - Mapped memory (`vkMapMemory`) is a guest-memory shadow, sent to the GPU process at `vkFlushMappedMemoryRanges`, `vkUnmapMemory` and queue submission, and fetched back for host-visible coherent memory at `vkInvalidateMappedMemoryRanges` and fence waits.
   - Mapping the GPU's memory straight into the guest's address space (a KVM slot over a dma-buf, as virtio-gpu's blob resources do) is a later stage, with its own addendum.

5. **OpenGL 1.x through the same process,** for 32-bit and WE programs:
   - `OPENGL` with Open Watcom's public ordinals;
   - calls batched into the same command stream;
   - array and pixel calls copy what their pointers name, as the specification's client state defines, bounded as every guest buffer is.

   PGL (contexts, `pglSwapBuffers`, visual configurations) is implemented from public documentation only. None is in `doc/sources.md` yet, so that step waits for one, and the TODO item keeps its 🚧 until then.

6. **Permissions:**
   - outside packages, on by default, with `WARPINE_GPU=off` to turn it off;
   - a package needs a `gpu` grant in its manifest (ADR-0211), off by default;
   - without the GPU process, `vkCreateInstance` returns `VK_ERROR_INITIALIZATION_FAILED` and GL contexts fail.

7. **In stages, each its own round with a stop:**
   1. the GPU process, its sandbox and its ring; a WE sample clears a swapchain image and presents it into a PM window;
   2. Vulkan's core for drawing (pipelines, buffers, images, descriptors, render passes, synchronisation), with selected tests from Khronos' conformance suite where its licence allows;
   3. OpenGL 1.x for both widths;
   4. PGL, once documented;
   5. zero-copy presentation and mapped memory.

## Consequences

- **What programs get:** WE programs get a standard Vulkan to port to and old programs get their OpenGL. No guest process loads a GPU driver.
- **Cost:**
  - every call crosses a process boundary, which batching keeps to a few round trips a frame;
  - until stage 5, presentation and mapped memory copy, which caps the frame rate below native.
- **Security:** a new process role and Landlock policy (`ci/check_desktop.sh` gains a GPU scenario), and fuzz targets for the command stream's decoder in the GPU process (ADR-0112).
- **Tests:**
  - the decoder's and the serialiser's round trips;
  - a sample's presented picture compared with a golden one, skipped where the host has no Vulkan;
  - CI runs Mesa's software Vulkan (lavapipe) and OpenGL (llvmpipe), so the tests cannot skip there.
- **Warpine's own (unverified):** the GPU process and its protocol; `VK_WRP_pm_surface`; `VULKAN`'s ordinals; the 1.3 cap and the allow-list; copies for mapped memory; `WARPINE_GPU` and the `gpu` grant (`doc/unverified.md`).
