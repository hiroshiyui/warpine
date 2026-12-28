# ADR-0217: OpenGL and Vulkan through a GPU process

- **Status:** Accepted (2026-12-24); stage 1 built (addendum 2026-12-25)
- **Date:** 2026-12-21
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0161 (the desktop server's GPU composition), ADR-0124 (seccomp roles), ADR-0111 (Landlock), ADR-0211 (application permissions), ADR-0123 (ordinals)
- **Sources:**
  - Khronos' [Vulkan specification](https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html) and its [loader interface](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderInterfaceArchitecture.md);
  - the [OpenGL 1.5 specification](https://registry.khronos.org/OpenGL/specs/gl/glspec15.pdf);
  - Open Watcom's `OPENGL` import library (its ordinals, already charted);
  - as designs to learn from, their structure only:
    Mesa's [Venus](https://docs.mesa3d.org/drivers/venus.html) and [virglrenderer](https://gitlab.freedesktop.org/virgl/virglrenderer), which carry a virtual machine's Vulkan and OpenGL to the host as a command stream.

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
   - The module serialises each call's structures, `pNext` chains included, for an allow-list of structures and extensions it knows. It refuses the rest:
     an unknown `sType` is `VK_ERROR_EXTENSION_NOT_PRESENT` or a skipped chain entry, as the specification allows.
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

## Addendum 2026-12-25: stage 1 as built (round sixty-five)

WE programs have Vulkan's instance, device, queue, fence, semaphore and command buffer calls, two commands (`vkCmdPipelineBarrier`, `vkCmdClearColorImage`), and a swapchain in a PM window:
49 calls. `samples/we_vulkan_test` makes them, `samples/we_vulkan_window` clears and presents pictures.

**The process** (`warpine --gpu-server`, `src/gpu/`; [twelve-factor VI, VIII and IX](https://12factor.net/): it keeps nothing, is one more process type, and may end at any time):
- **One for each program, not one a session** as decision 1 had it, and as it was first built. The round's review showed why:
  a driver does not check what it is asked, so a pool freed twice or a null pointer corrupts or ends its process, and in a shared one that is every other program's device too.
  Checking each rule of Vulkan's in Warpine would be a validation layer of our own. The price is a driver loaded for each program that uses Vulkan.
- A program's process starts it when it makes an instance, and passes it one end of a socket pair as its standard input: there is no address to find or guard.
  It ends at once when the program does, even during a call that never returns.
  A call that takes longer than 60 s counts as a hung driver, and the device as lost.
- Its Landlock policy has the graphics devices and the system's files; no drive, nothing of the home directory and nothing of the session's.
  Its seccomp role is `Gpu`. Vulkan's layers are off (`VK_LOADER_LAYERS_DISABLE=~all~`): they come from the environment and from files anyone may have put there.
- The loader library is opened by name at run time (`dlopen`), so Warpine has no build or start dependency on it. `ash` (MIT or Apache-2.0) gives the types.

**The messages:** no ring.
A program's calls are written one after the other into 1 MB of shared memory, and the server copies the batch out before it reads any of it, so nothing it has checked can change.
Calls without an answer wait for the next that has one.

**The tables** (decision 2): `gen_vulkan` makes them from Khronos' registry and `targets/os2api.def`:
what each call passes, what may extend which structure, and the call on the driver. It refuses to generate what the tables cannot say.
A call is added by its line in the `.def`.
- A structure in a `pNext` chain the tables do not know is left out, and the program's log (at `debug`) says so.
- Handles are the server's numbers, for dispatchable objects too. A handle that names nothing ends the program's link, and it hears that its device is lost.

**The window** (decision 3): the swapchain's images are the server's.
A present copies one to memory shared with the program's process, which draws it into the window's surface like anything else drawn there.
A new swapchain's images are cleared, since their memory may hold another program's pictures, and a program's swapchains take 4 GB at most; FIFO is paced by the display's period.

**A package** (decision 6) names the device `gpu` in a manifest of format 6.
A graphics process its own process started would be inside the sandbox, without the GPU, so its anchor outside the namespaces starts one each time it asks, at most four at a time.
A package it starts in turn gets no more than it has.
A program confined by a permissions file, and a package without namespaces, get one graphics process before their sandbox closes, and no second one after a crash.

**Changed from the decision:**
the "render node alone" of decision 1 became the graphics devices, since NVIDIA's driver has several files of its own; `vkGetInstanceProcAddr` is joined by ordinals for every call, so that a program may link them.

**Left for the next stages:**
- Drawing itself: buffers, images, memory, pipelines, descriptors (stage 2).
  The tables then need arrays whose type another member names (`VkWriteDescriptorSet`), lengths that are computed (`codeSize / 4`), chains that are written (the `…2` calls) and floating point arguments.
- Khronos' swapchain revision 69 and later (`vkAcquireNextImage2KHR`, device groups).
- A program a package starts gets no link of its own.
- Timeline semaphores: a program may wait for a queue before the call that signals it, so those waits have to be asked in parts first. `VkSemaphoreTypeCreateInfo` is left out like a structure Warpine does not know.

## Addendum 2026-12-25: stage 2's first half as built (round sixty-six a)

WE programs have 88 calls more, 137 in all:
Vulkan 1.1's queries, memory and buffers, images, views and samplers, copies, blits, resolves and clears, events, query pools, timeline semaphores, private data, and Vulkan 1.3's commands for all that.
`samples/we_vulkan_memory` and `we_vulkan_sync` prove each by what the program reads back, on lavapipe in CI and by hand on NVIDIA's driver and under Khronos' validation layer.

**Mapped memory is a copy** (decision 4).
The driver's mapping stays in the graphics process for as long as the memory lives, and is zeroed when it is allocated.
The program gets memory of its own, in the reservation area where there is one.
- **When.** The program's writes go to the device before a submission, `vkSetEvent`, `vkSignalSemaphore`, a flush and an unmapping.
  The device's come back after a wait that succeeded, an invalidation and a mapping.
  Those are the points where Vulkan has the two sides meet; a program that polls mapped memory instead waits forever, until stage 5 maps the memory itself.
- **What.** Each side's bytes are compared with what both last had, and only those that differ are copied.
  Copying whole ranges would undo what the other side wrote next to them, which coherent memory allows. Pages the program never touched are not looked at.
- **From where.** What comes back is read only where a buffer or image was bound whose usage lets a device write it. Allocators map large blocks for good, and most of such a block is written by the program alone.
- **What it costs:** 16 MB there in about 28 ms, 64 MB back in about 47 ms (release build, an RTX 3060).

**The memory types a program is told.** Where a device has memory that is visible, coherent and cached, the others are said not to be visible to the host.
Everything mapped is read by a processor here, and reading a graphics card's own memory over the bus, or uncached memory, is about a hundred times slower.
Sparse resources are not offered.

**Every wait is asked in parts.** The program's side has one link, and what ends a wait may be another thread's call:
a timeline semaphore's signal may come after the work that waits for it.
So `vkQueueWaitIdle` and `vkDeviceWaitIdle` submit a fence to each queue and wait for those, and a query told to wait is asked again.
A present submits its copy and asks whether it has ended, for a second at most; a picture that takes longer gets into the window at the next wait or `vkAcquireNextImageKHR`.
That was what kept timeline semaphores out of stage 1.

**The tables** learned structures the driver fills in with their chains (the `…2` calls, 64 in an array at most), and outputs a driver may leave as they were (query results that are not ready).
Answers may be 1 MB, through the shared memory.

[Twelve-factor](https://12factor.net/) VI and IX hold as before: all that must outlive a call is on the program's side or in the driver's own objects, and the process may end at any time.

**Left for the second half:** pipelines, shaders, descriptors, render passes and compute; device groups; sparse binding. Memory that cannot be mapped begins with whatever the host's driver leaves in it. Known limits:
- A swapchain tells that an image is taken through the device's first queue, so it is not told while work on that queue waits for the program. A queue of Warpine's own would end that.
- In memory that is not coherent, a program that did not invalidate and writes the very value it last had is not seen to have written. Sending whole ranges instead would overwrite what the device wrote beside it.
- One reading of query results brings 1 MB at most.

## Addendum 2026-12-25: stage 2's second half as built (round sixty-six b)

Shaders, descriptors, compute and graphics pipelines, render passes, rendering without them, dynamic state and draws: 80 calls more, 217 in all.

**The tables grew where Vulkan's structures are not plain.** The first half's tables knew lengths that a member gives and pointers that always count. Now they also know:
- an array whose kind another member names (`VkWriteDescriptorSet`), and lengths that are computed (`codeSize / 4`, one bit a sample);
- floating point arguments, which the calling convention puts into XMM registers;
- **members Vulkan ignores in the case at hand**, which a correct program may leave as garbage. Where one other member decides, the generator's table says so.
  For the state of a pipeline what decides is scattered over it (its dynamic state, its subpass, its shaders), and copying all those rules would be a second Vulkan.
  There a pointer that cannot be read, or leads to a structure of another type, is sent as none.
  When it did count, the driver gets a pipeline without that state, which can harm only the program's own graphics process.

**Two things stay on the program's side.**
A descriptor update template describes data only the program has, so `vkUpdateDescriptorSetWithTemplate` becomes a plain update there.
Pipeline creation feedback is written through a chain that is `const`; it is not brought back, and says "not valid", as Vulkan allows.

**Conformance.** Khronos' suite is a C++ framework with hundreds of thousands of cases, and porting that is a project of its own.
Chosen cases are written again in C with their own shaders (`samples/we_vulkan_cts`, Apache-2.0, which ADR-0175 allows):
54, for compute, storage images, barriers, and simple draws in four ways.
They pass on lavapipe and on NVIDIA's driver, and Khronos' validation layer has no complaint about any of the Vulkan samples of this half.
That is evidence, not a claim of conformance.

**SPIR-V is committed** beside each sample's GLSL (`tools/shaders.sh`), so that building a sample needs no shader compiler.

[Twelve-factor](https://12factor.net/) II and V: what a build needs is declared and pinned, and the step that needs a further tool is apart from it.

**Left open:**
- making a pipeline holds the program's one link, so its other threads wait, and the 60 s for a hung driver count there too;
- a shader of more than about 1 MB in one call. A pipeline cache is said to be no larger than that, since a program that asks until nothing is missing would ask for ever; an update of more descriptors goes in parts;
- device groups, sparse binding, extensions beyond the swapchain;
- most of the conformance suite.

## Addendum 2026-12-25: OpenGL ES through EGL

- **Status:** Accepted (2026-12-25); built 2026-12-26 (below)
- **Sources:**
  - Khronos' [EGL 1.5](https://registry.khronos.org/EGL/specs/eglspec.1.5.pdf), [OpenGL ES 2.0](https://registry.khronos.org/OpenGL/specs/es/2.0/es_full_spec_2.0.pdf) and [OpenGL ES 3.2](https://registry.khronos.org/OpenGL/specs/es/3.2/es_spec_3.2.pdf) specifications;
  - their registries, [`egl.xml`](https://github.com/KhronosGroup/EGL-Registry) and [`gl.xml`](https://github.com/KhronosGroup/OpenGL-Registry) (Apache-2.0);
  - [`EGL_MESA_platform_surfaceless`](https://registry.khronos.org/EGL/extensions/MESA/EGL_MESA_platform_surfaceless.txt), [`EGL_EXT_platform_device`](https://registry.khronos.org/EGL/extensions/EXT/EGL_EXT_platform_device.txt) and [`EXT_robustness`](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_robustness.txt).

**Why.** The maintainer asked for OpenGL ES beside OpenGL 1.x.
It is the usual graphics API of phones and small boards, where Warpine may run some day, and much portable software has a renderer for it.
It also has what OpenGL on OS/2 lacks a public source for: EGL, a documented standard for tying contexts to windows, where PGL (decision 5) still waits for one.

**Decision:**

1. **OpenGL ES 2.0 and 3.x, for WE programs.** The version offered is the host's, 3.2 at most. ES 1.x is left out, since OpenGL 1.x covers that kind of drawing.
   32-bit programs come later, if asked: OS/2 had no OpenGL ES, so none waits for it.

2. **EGL 1.5 ties it to PM windows.**
   - `EGLNativeWindowType` is an `HWND`, as it is on Windows. The display is `EGL_DEFAULT_DISPLAY`; there are no native pixmaps.
   - EGL's calls on displays, configurations, contexts and surfaces are served by hand, as the Vulkan surface calls are.
   - `eglBindAPI(EGL_OPENGL_API)` can come once OpenGL 1.x is built. A new program then needs no PGL for its windows; an old one that calls PGL still does.

3. **It runs in the program's graphics process, on the host's own driver:** `libEGL` and `libGLESv2`, opened by name at run time like the Vulkan loader, without a window system.
   - A window's surface is an offscreen one of the window's size there. `eglSwapBuffers` copies it into the window's surface, so every compositor path shows it unchanged, and `eglSwapInterval` keeps the display's pace as FIFO does.
   - A context is current to a thread, and a program has one link: each batch says whose thread it is, and the process makes that thread's context current before running it.
   - Rejected: **ANGLE**, OpenGL ES as a library on top of Vulkan. It would need most of Vulkan's drawing first and a large C++ port. It stays the way out for a host that has Vulkan and no OpenGL ES.

4. **The calls come from tables** generated from the two registries, as Vulkan's do, with what OpenGL 1.x (stage 3) adds for calls whose pointers have computed lengths. By hand:
   - vertex arrays in the program's own memory, copied at each draw, with the index array read for the range it reaches;
   - `glMapBufferRange`, by a copy as in decision 4;
   - pixel transfers, whose size follows from the pack and unpack state.

   Shaders go through as text; the host's driver compiles them. Extensions are an allow-list, and `glGetString` names only those.

5. **What goes wrong:** contexts are made with robust buffer access where the driver has it. A driver that crashes or hangs is `EGL_CONTEXT_LOST`, and a new display connection starts a new process.

6. **Permission:** the same `gpu` grant and `WARPINE_GPU` as Vulkan. Nothing new to ask a user about.

7. **Its stage** comes after OpenGL 1.x (stage 3) and before PGL (stage 4). It begins with EGL and ES 2.0, and a sample that turns a triangle in a PM window; ES 3.x follows in the same tables.

The [twelve-factor](https://12factor.net/) principles behind it are stage 1's: a process that keeps nothing and may end at any time (VI, IX), and the host's driver as an attached resource (IV).

**Consequences:**
- WE programs get a second modern API, and the one most portable code already has.
- Asking for an error (`glGetError`) or a value waits for the other process, so a program that does it after each call is slow. State the program's side can know may be kept there.
- CI needs Mesa's EGL and OpenGL ES (llvmpipe) in its image; the message decoder's fuzz target covers the new tables.
- **Warpine's own (unverified):** the modules' names and ordinals, an `HWND` as the native window, the version cap, the list of extensions, and presentation by copies.

### Built in round sixty-seven b (2026-12-26)

Two modules, `EGL` (44 calls) and `GLESV2` (all 358 calls of OpenGL ES 2.0 to 3.2), for WE programs. What the building decided:

- **OpenGL and OpenGL ES share 49 names** (`glClear`), so a name alone no longer says which module a program means.
  `lx-link` knows each call by its module too (`GLESV2.glClear`), and the headers of OpenGL ES name it so. A program may use both.
- **A surface is a pbuffer of the host's**, one for each window, made anew when the window has changed its size:
  at a swap, and before the first draw, clear or viewport of a frame.
  A context of Warpine's own in each configuration reads the picture, so none of that touches the program's state.
- **Offsets and pointers look alike in OpenGL ES.**
  The graphics process asks the driver whether a buffer is bound before it passes an offset on, and before a draw whether every enabled array is in a buffer or came with it.
  How long a `glGet*` output is, it finds by asking twice.
- **An array that is on but nowhere** (its buffer deleted, its memory gone, or below 64 KB, where only offsets are) is switched off for the draw.
  Programs leave such arrays on when their shaders do not use them, and drivers draw all the same.
- **No compiled programs from outside.** A driver reads back what it once compiled nearly unchecked, and a program could have made it up.
  So OpenGL ES says it has no binary formats, and refuses `glProgramBinary` and `glShaderBinary`.
  A Vulkan pipeline cache begins with a program's data only when this graphics process gave it out, and empty otherwise.
  A cache kept in a file therefore no longer helps the next run.
- **`glPixelStorei` takes OpenGL ES' own names only.** A driver may have more by extensions no program is told of, and a picture would lie elsewhere than was reckoned.
- **A mapped buffer is a copy** in the program's memory. A map for writing only is read first unless the program gives up its content; `GL_MAP_UNSYNCHRONIZED_BIT` is not passed on.
- **Rejected:** framebuffer objects for windows, as OpenGL 1.1 has them here. OpenGL ES programs bind framebuffer 0 and ask about it, so each such call would need translating.

Left out, and answered with EGL's own errors:
images, pixmaps, platform displays and windows, textures bound to surfaces, preserved buffers, `eglBindAPI(EGL_OPENGL_API)`, and OpenGL ES 1.x.
`glDebugMessageCallback` is taken and never calls; the messages can be read with `glGetDebugMessageLog`.

### The teapot (round sixty-seven c, 2026-12-26)

`samples/we_teapot` draws one scene by all three APIs:
the same corners, colours and light (`material.h` is read by C and by the shaders), and the light reckoned at each corner, the way OpenGL 1.1 does it.
One golden picture therefore stands for all three, and a fault in one shows as a difference from the others.
The test runs each alone, all three one after the other in one process, and a change of the renderer by the menu.

## Addendum 2026-12-25: stage 3, OpenGL 1.1 with PGL and GLU (round sixty-seven)

- **Status:** Accepted (2026-12-25); built
- **Sources:**
  - the [OpenGL 1.1](https://registry.khronos.org/OpenGL/specs/gl/glspec11.pdf) and [GLU 1.3](https://registry.khronos.org/OpenGL/specs/gl/glu1.3.pdf) specifications, and Khronos' registry [`gl.xml`](https://github.com/KhronosGroup/OpenGL-Registry) (Apache-2.0, pinned by `vendor/setup_opengl_registry.sh`);
  - IBM's *OpenGL on OS/2 Warp* of the Toolkit 4.5, [mirrored in HTML](https://komh.github.io/os2books/os2tk45/oglbase/), for PGL;
  - Open Watcom's `GL/pgl.h`, `GL/glu.h` and its import library for the ordinals of `OPENGL.DLL`;
  - [EGL 1.5](https://registry.khronos.org/EGL/specs/eglspec.1.5.pdf) with `EGL_MESA_platform_surfaceless`, `EGL_EXT_platform_device` and `EGL_KHR_surfaceless_context`, for the host's side.

**What changed since decision 5:** PGL is documented after all. The book and the ordinals above are public, so stage 4 no longer waits.
OpenGL can be neither used nor tested without a context in a window, so PGL's part about those is in this stage. Stage 4 keeps the rest.

**Decision:**

1. **`OPENGL` is one module for both widths**, with IBM's public ordinals 1 to 410: 336 `gl` calls, exactly OpenGL 1.1's, GLU and PGL.
   A 32-bit program passes its arguments on the stack, a WE program by the System V ABI; one table says which are integers, floats, doubles and pointers.

2. **The program's side keeps OpenGL's client state** (`loader/opengl.rs`):
   vertex arrays, `glPixelStore`, the client attribute stack, the feedback and selection buffers' places.
   What a call reads from memory goes with it, tightly packed. A draw sends only the vertices it reaches, its indices told from the first of them.
   Calls without an answer wait for the next that has one, so a program that asks `glGetError` after every call is slow.

3. **The graphics process** (`gpu/gl/`) runs the calls on the host's compatibility profile, in EGL contexts without a surface. It takes a GPU's OpenGL before a software one, and a context with robust access where there is one.
   - A window's buffers are renderbuffers in a framebuffer object. The names a program knows (`GL_BACK`, `GL_FRONT` …) are translated both ways.
   - A context of Warpine's own in each family of sharing contexts makes the buffers, reads the pictures and copies the back buffer to the front one, so none of that touches the program's state.
   - Every length is reckoned again there, by the same rules. A message that says another ends the link.
     So does a vertex array switched on by `glEnable`, which some drivers take: only a draw's own arrays are ever set.
     An evaluator's strides must say that its points are tightly packed.
   - A call that fails changes nothing in the program's memory. The driver is asked for its error before and after a call that writes there, and what it says is kept for the program's own `glGetError`.

4. **PGL** (`loader/opengl_pgl.rs`): a process has one current context, on one window, for all its threads.
   Two configurations are offered, with one buffer and with two, 8 bits a colour, 24 of depth and 8 of stencil.
   `pglSwapBuffers` keeps the display's pace, as FIFO does.
   A window's buffers follow its size at the next `pglMakeCurrent`, swap, `glViewport`, `glFlush` or `glFinish`.

5. **GLU is Warpine's own code**, after the specification: matrices, projections, scaled pictures and mipmaps, quadrics. Its polygon tessellators and NURBS wait for stage 4, with the callbacks they need. Until then they answer 0 or nothing.

6. **What a host driver has beyond OpenGL 1.1 is not offered.** `glGetString` says 1.1, with an allow-list of extensions that add no call.

Rejected:
- **Mesa's software renderer inside Warpine:** a large dependency, and slow. The host's driver is an attached resource already ([twelve-factor](https://12factor.net/) IV), Mesa's own software one among them.
- **Pbuffers for windows:** NVIDIA's have no front buffer, and they cannot change their size.
- **Loading the driver into the program's process:** decision 1 of this record stands. The process that has it keeps nothing and may end at any time (VI, IX).

**Consequences:**
- Programs of OS/2's own time that draw with OpenGL can run, and WE programs have the same API.
- When the graphics process ends, OpenGL calls do nothing, `glGetError` says `GL_NO_ERROR` (a program that reads errors to the end would not come to one otherwise), and `glGetString` gives NULL. A new context starts a new process.
- Colour-index configurations, overlays and stereo are not there; `pglChooseConfig` answers NULL for them. (Accumulation buffers came with stage 4.)
- A window that changes its size loses what was drawn, until the program draws again.
- **Warpine's own (unverified):**
  `pglChooseConfig` gives the structure and not a list, where the book says one and the header the other; `pglQueryCapability` answers 1; PGL's version 1.0; `pglIsIndirect` tells what the program asked for, though both kinds draw alike;
  two contexts on one window have buffers of their own; `pglMakeCurrent` on another window refused while a display list is open; the header before a configuration that makes `free()` harmless;
  the limits (256 contexts, 2^28 pels of buffers, 256 MB of data a call, 2^22 vertices a quadric).

## Addendum 2026-12-26: stage 4, the rest of GLU and PGL (round sixty-eight)

- **Status:** Accepted (stage 4 of this record); built
- **Sources:** those of stage 3. The tessellator and NURBS follow the GLU specification's chapters 5 and 7; the evaluators they end in, OpenGL 1.1's section 5.1.

**Decision:**

1. **GLU calls the program back between two of its calls, not from inside.**
   `gluTessEndPolygon` cuts the whole polygon first, then tells the pieces as a call chain on the program's thread (ADR-0026), with no lock held.
   So a callback may draw, begin another polygon or never come back, and an exception or `longjmp` out of one only drops what was not told yet (ADR-0207).

2. **The tessellator is Warpine's own**, not a port of SGI's.
   It puts the corners on a grid of integers and reckons there without rounding, so the order of edges is never in doubt, which is where such code goes wrong.
   Only the corners where edges cross are rounded, to the grid. The price:
   corners nearer to each other than about a billionth of the polygon's size become one, and pieces are single triangles.

3. **NURBS become Bezier pieces for the driver's evaluators.** Only the pieces a trimming curve crosses are cut by the tessellator, in the surface's parameters.
   What a surface may cost is reckoned before it is drawn, and too much is refused: the work is done while the program's other threads wait for OpenGL.

4. **GPI draws into a bitmap, not into the window.**
   `pglWaitGL` copies the front buffer into the bitmap of a memory presentation space, as the book describes indirect contexts, and `pglWaitPM` sends it back.
   It costs two copies of the window for each turn, and only for programs that ask for it.

5. **The graphics process keeps accumulation buffers** in memory of its own, 16 bits a colour, since no framebuffer object has one.
   `glAccum` reads and writes the picture there; the program sees no difference but in display lists, where it is refused.

6. **`pglCopyContext` asks and sets.** EGL has no call that copies state, so the graphics process asks one context for each value of the groups named and sets it in the other. Neither the program's matrices nor its error change.

**Left out:** colour-index contexts and palettes. No host driver draws colour indices any more. A rasteriser of our own for them would be a second OpenGL. Such programs are told so by `pglChooseConfig`, as on a display that has none.

Rejected:
- **Porting SGI's libtess** (SGI Free Software License B, compatible): C code that calls back from its depths, where Warpine's calls into a program are steps between which no host frame stays.
- **Evaluating NURBS in Warpine:** the driver has evaluators, with normals and colours, and `GL_AUTO_NORMAL` then works as the specification says.
- **GPI drawing into the window itself between the waits:** its pels could not be read by OpenGL, and the next swap would lose them without a trace.

## Addendum 2026-12-26: stage 5, shared memory (round sixty-nine)

- **Status:** Accepted (stage 5 of this record); built
- **Sources:** the Vulkan specification's [`VK_EXT_external_memory_host`](https://registry.khronos.org/vulkan/specs/latest/man/html/VK_EXT_external_memory_host.html) and its chapters on memory allocation and external memory.

**Context.** Mapped memory was a copy, compared page by page. On the developer's machine bringing back 64 MB took 584 ms, and a program that waited by reading mapped memory waited for ever.

**Decision:**

1. **The graphics process owns the memory and lends it to the driver.**
   It makes a sealed memfd, imports its mapping as the allocation, and hands the descriptor to the program when it maps the memory.
   Any driver with the extension will do (tried: NVIDIA's and Mesa's software):
   the driver stays an attached resource behind one interface ([twelve-factor](https://12factor.net/) IV).

2. **The program maps it past 4 GB**, in 4 GB of guest-physical addresses of their own (`WE_SHARED_BASE`), a KVM slot added at the first such mapping.
   The program's process checks the seals, the size and that the pages are ordinary ones (not huge) before it maps anything, so the graphics process cannot make an access fault by cutting the file.
   Its pages count as committed.

3. **What is shared:** allocations of visible and coherent types with nothing more in their chain than allocation flags, 512 of them and 4 GB at most.
   Buffers are made for such memory, and linear images.
   Other images are kept to types a program cannot map, where there are any, so that a driver may still compress them.
   Vulkan lets an implementation say so by `memoryTypeBits`. One rule of Vulkan's is broken where there is no way round it:
   a linear image made with contents (`VK_IMAGE_LAYOUT_PREINITIALIZED`), or one the driver does not say it can share, is made as the program asks and may be bound to shared memory.
   No driver tried minds.

4. **The copies stay** for everything else: a driver without the extension, `WARPINE_HIGH_MEMORY=pool`, an allocation for one image alone.
   A program sees no difference but the time and what a loop on mapped memory finds. `WARPINE_GPU_COPIES=1` asks for the copies:
   a switch for tests and for finding faults, read from the environment (III), and no user setting.

5. **A swapchain's picture is the copy command's own target**, where before a buffer lay between.
   A lock for each swapchain keeps the next picture from being copied while another thread still shows the last.
   The program's process then draws it into its window by rows (`DrawOp::Pels`).

**Measured** on the developer's machine (release build; a card / Mesa's software):

| | before | after |
|---|---|---|
| 16 MB to the device | 43 / 44 ms | 3.0 / 1.3 ms |
| 64 MB back | 584 / 560 ms | 27.5 / 5.8 ms |
| 400 pictures of 1280 × 720 | 3.0 / 2.8 s | 1.2 / 0.45 s |

Rejected:
- **dma-buf or opaque descriptors of the driver's own memory:** mapping them in another process is not promised by Vulkan, and a card's memory behind a KVM slot depends on the driver.
- **The window's picture on the card all the way to the desktop:** SDL has no portable import, and PM must be able to read a window's pels. One copy into the window's surface is left.

**Left open:** OpenGL ES's mapped buffers are copies still; whether a driver could share them was not looked into.

**Consequences:** a program can now change memory while the driver reads it. That harms its own graphics process at most, as a wrong command always could.
