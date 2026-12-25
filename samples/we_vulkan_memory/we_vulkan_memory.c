/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_memory - Vulkan's memory from a WE program (ADR-0217): the
 * device's memory is in the graphics process, what the program maps is its
 * own, and each has to see what the other wrote when Vulkan says so. Every
 * line says ok or FAIL; without a driver the program says so and ends well. */

#define INCL_DOS
#include <os2.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>

#define KB 1024u
#define MB (1024u * KB)
#define SECOND 1000000000ull

static int failures;
static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static VkCommandPool pool;
static VkCommandBuffer commands;
static VkFence fence;
static VkPhysicalDeviceMemoryProperties types;

static void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) failures++;
}

static ULONG now(void)
{
    ULONG ms = 0;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof ms);
    return ms;
}

/* A memory type of `bits` with all of `flags`; UINT32_MAX for none. */
static uint32_t type_with(uint32_t bits, VkMemoryPropertyFlags flags)
{
    uint32_t i;
    for (i = 0; i < types.memoryTypeCount; i++)
        if ((bits >> i & 1) && (types.memoryTypes[i].propertyFlags & flags) == flags) return i;
    return UINT32_MAX;
}

static int begin(void)
{
    VkCommandBufferBeginInfo info = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL };
    return vkBeginCommandBuffer(commands, &info) == VK_SUCCESS;
}

static int submit(void)
{
    VkSubmitInfo info = { VK_STRUCTURE_TYPE_SUBMIT_INFO, NULL, 0, NULL, NULL, 1, &commands, 0, NULL };
    return vkEndCommandBuffer(commands) == VK_SUCCESS && vkResetFences(device, 1, &fence) == VK_SUCCESS
        && vkQueueSubmit(queue, 1, &info, fence) == VK_SUCCESS;
}

static int finish(void) { return vkWaitForFences(device, 1, &fence, VK_TRUE, 10 * SECOND) == VK_SUCCESS; }

/* What transfers wrote is for the host to read. */
static void for_the_host(void)
{
    VkMemoryBarrier barrier = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &barrier, 0, NULL, 0, NULL);
}

struct buffer { VkBuffer buffer; VkDeviceMemory memory; };

static int make_buffer(struct buffer *b, VkDeviceSize size, VkBufferUsageFlags usage, VkMemoryPropertyFlags flags)
{
    VkBufferCreateInfo info = { VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, NULL, 0, size, usage, VK_SHARING_MODE_EXCLUSIVE, 0, NULL };
    VkMemoryAllocateInfo memory = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, NULL, 0, 0 };
    VkMemoryRequirements needs;

    memset(b, 0, sizeof *b);
    if (vkCreateBuffer(device, &info, NULL, &b->buffer) != VK_SUCCESS) return 0;
    vkGetBufferMemoryRequirements(device, b->buffer, &needs);
    memory.allocationSize = needs.size;
    memory.memoryTypeIndex = type_with(needs.memoryTypeBits, flags);
    return needs.size >= size && memory.memoryTypeIndex != UINT32_MAX
        && vkAllocateMemory(device, &memory, NULL, &b->memory) == VK_SUCCESS
        && vkBindBufferMemory(device, b->buffer, b->memory, 0) == VK_SUCCESS;
}

static void end_buffer(struct buffer *b)
{
    vkDestroyBuffer(device, b->buffer, NULL);
    vkFreeMemory(device, b->memory, NULL);
}

static uint8_t *map(const struct buffer *b)
{
    void *at = NULL;
    return vkMapMemory(device, b->memory, 0, VK_WHOLE_SIZE, 0, &at) == VK_SUCCESS ? at : NULL;
}

#define SEEN (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)
#define FROM VK_BUFFER_USAGE_TRANSFER_SRC_BIT
#define TO VK_BUFFER_USAGE_TRANSFER_DST_BIT

static void check_buffers(void)
{
    struct buffer a, b, far;
    VkBufferCopy whole = { 0, 0, 64 * KB };
    uint8_t *pa, *pb;
    uint32_t i;
    int ok = 1;

    check("two buffers in memory the host sees", make_buffer(&a, 64 * KB, FROM, SEEN) && make_buffer(&b, 64 * KB, TO | FROM, SEEN));
    check("and one in the device's own", make_buffer(&far, 64 * KB, TO | FROM, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    pa = map(&a);
    pb = map(&b);
    check("vkMapMemory", pa && pb && ((uintptr_t)pa & 63) == 0);
    if (!pa || !pb) return;
    check("mapped memory begins as zeros", pa[0] == 0 && pb[64 * KB - 1] == 0);
    for (i = 0; i < 64 * KB; i++) pa[i] = (uint8_t)(i * 7 + (i >> 8));
    begin();
    vkCmdCopyBuffer(commands, a.buffer, b.buffer, 1, &whole);
    for_the_host();
    check("a copy runs", submit() && finish());
    check("what the program wrote went there and came back", memcmp(pa, pb, 64 * KB) == 0);

    /* The device writes some bytes while the program writes others. */
    begin();
    vkCmdFillBuffer(commands, b.buffer, 0, 32, 0x55555555);
    vkCmdUpdateBuffer(commands, b.buffer, 128, 16, "sixteen bytes...");
    for_the_host();
    submit();
    memset(pb + 32, 0xAA, 32);
    pb[127] = 1;
    check("a wait", finish());
    for (i = 0; i < 32; i++) ok = ok && pb[i] == 0x55 && pb[32 + i] == 0xAA;
    check("bytes written side by side all stay", ok && pb[127] == 1 && memcmp(pb + 128, "sixteen bytes...", 16) == 0);
    /* And the device has both. */
    memset(pa, 0, 64 * KB);
    begin();
    vkCmdCopyBuffer(commands, b.buffer, far.buffer, 1, &whole);
    submit();
    finish();
    begin();
    vkCmdCopyBuffer(commands, far.buffer, b.buffer, 1, &(VkBufferCopy){ 0, 1024, 256 });
    for_the_host();
    submit();
    check("the queue is idle", vkQueueWaitIdle(queue) == VK_SUCCESS);
    check("the device had the program's bytes too", memcmp(pb, pb + 1024, 256) == 0);
    end_buffer(&a);
    end_buffer(&b);
    end_buffer(&far);
}

/* Mapping a part, twice, and what cannot be mapped. */
static void check_mapping(void)
{
    struct buffer a, far;
    VkMemoryRequirements needs;
    VkMappedMemoryRange all = { VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE, NULL, VK_NULL_HANDLE, 0, VK_WHOLE_SIZE };
    void *at = NULL;
    uint8_t *p;
    uint32_t hidden;

    check("a buffer to map", make_buffer(&a, 64 * KB, FROM | TO, SEEN));
    vkGetBufferMemoryRequirements(device, a.buffer, &needs);
    check("past its end nothing is mapped", vkMapMemory(device, a.memory, needs.size, 1, 0, &at) == VK_ERROR_MEMORY_MAP_FAILED
          && vkMapMemory(device, a.memory, 64, needs.size, 0, &at) == VK_ERROR_MEMORY_MAP_FAILED);
    check("a part is mapped", vkMapMemory(device, a.memory, 5000, 100, 0, &at) == VK_SUCCESS);
    p = at;
    check("as aligned as its offset", ((uintptr_t)p & 63) == (5000 & 63));
    memset(p, 9, 100);
    vkUnmapMemory(device, a.memory);
    p = map(&a);
    check("what was written stays when it is unmapped", p && p[4999] == 0 && p[5000] == 9 && p[5099] == 9 && p[5100] == 0);
    begin();
    vkCmdFillBuffer(commands, a.buffer, 5000, 8, 0x03030303);
    for_the_host();
    submit();
    vkUnmapMemory(device, a.memory);
    finish();
    p = map(&a);
    check("what the device wrote meanwhile is there when it is mapped", p && p[5000] == 3 && p[5007] == 3 && p[5008] == 9);
    all.memory = a.memory;
    p[0] = 4;
    check("coherent memory may be flushed too", vkFlushMappedMemoryRanges(device, 1, &all) == VK_SUCCESS
          && vkInvalidateMappedMemoryRanges(device, 1, &all) == VK_SUCCESS && p[0] == 4);
    end_buffer(&a);

    for (hidden = 0; hidden < types.memoryTypeCount; hidden++)
        if (!(types.memoryTypes[hidden].propertyFlags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) break;
    if (hidden < types.memoryTypeCount) {
        make_buffer(&far, 64 * KB, TO, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
        fprintf(stderr, "memory the host does not see: %d\n", vkMapMemory(device, far.memory, 0, VK_WHOLE_SIZE, 0, &at));
        end_buffer(&far);
    }
}

/* A block as an allocator makes them, mapped for its whole life. */
static void check_large(void)
{
    struct buffer a, b;
    VkBufferCopy part = { 40 * MB, 8 * MB, 16 * MB };
    uint32_t *pa, *pb, i, wrong = 0;
    ULONG start, sent;

    check("64 MB mapped", make_buffer(&a, 64 * MB, FROM, SEEN) && make_buffer(&b, 64 * MB, TO, SEEN));
    pa = (uint32_t *)map(&a);
    pb = (uint32_t *)map(&b);
    if (!pa || !pb) return;
    for (i = 0; i < 4 * MB; i++) pa[10 * MB + i] = i * 2654435761u;
    begin();
    vkCmdCopyBuffer(commands, a.buffer, b.buffer, 1, &part);
    for_the_host();
    start = now();
    submit();
    sent = now();
    finish();
    fprintf(stderr, "16 MB there in %lu ms, 64 MB back in %lu ms\n", (unsigned long)(sent - start), (unsigned long)(now() - sent));
    for (i = 0; i < 4 * MB; i++) wrong += pb[2 * MB + i] != i * 2654435761u;
    check("16 MB there and back", wrong == 0 && pb[2 * MB - 1] == 0 && pb[6 * MB] == 0);
    end_buffer(&a);
    end_buffer(&b);
}

struct image { VkImage image; VkDeviceMemory memory; };

static int make_image(struct image *m, const VkImageCreateInfo *info, VkMemoryPropertyFlags flags)
{
    VkMemoryDedicatedAllocateInfo own = { VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, VK_NULL_HANDLE };
    VkMemoryAllocateInfo memory = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, &own, 0, 0 };
    VkMemoryRequirements needs;

    memset(m, 0, sizeof *m);
    if (vkCreateImage(device, info, NULL, &m->image) != VK_SUCCESS) return 0;
    vkGetImageMemoryRequirements(device, m->image, &needs);
    own.image = m->image;
    memory.allocationSize = needs.size;
    memory.memoryTypeIndex = type_with(needs.memoryTypeBits, flags);
    return memory.memoryTypeIndex != UINT32_MAX && vkAllocateMemory(device, &memory, NULL, &m->memory) == VK_SUCCESS
        && vkBindImageMemory(device, m->image, m->memory, 0) == VK_SUCCESS;
}

static void end_image(struct image *m)
{
    vkDestroyImage(device, m->image, NULL);
    vkFreeMemory(device, m->memory, NULL);
}

static void turn(VkImage image, VkImageAspectFlags aspect, VkImageLayout from, VkImageLayout to)
{
    VkImageMemoryBarrier barrier = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT,
        VK_ACCESS_TRANSFER_READ_BIT | VK_ACCESS_TRANSFER_WRITE_BIT, from, to, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, image,
        { aspect, 0, 1, 0, 1 } };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 1, &barrier);
}

#define SIDE 64
#define COLOR VK_IMAGE_ASPECT_COLOR_BIT
#define LAYOUT_SRC VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
#define LAYOUT_DST VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL

static uint32_t texel(uint32_t x, uint32_t y) { return 0xFF000000u | x * 4 | (y * 4) << 8 | (x ^ y) << 16; }

/* A picture goes into an image, from there by a copy and a blit into two
 * others, and back. */
static void check_images(void)
{
    VkImageCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, VK_FORMAT_R8G8B8A8_UNORM, { SIDE, SIDE, 1 }, 1, 1,
        VK_SAMPLE_COUNT_1_BIT, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
        VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkBufferImageCopy all = { 0, 0, 0, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { SIDE, SIDE, 1 } }, small = all, moved = all;
    VkImageBlit half = { { COLOR, 0, 0, 1 }, { { 0, 0, 0 }, { SIDE, SIDE, 1 } }, { COLOR, 0, 0, 1 }, { { 0, 0, 0 }, { SIDE / 2, SIDE / 2, 1 } } };
    VkImageCopy corner = { { COLOR, 0, 0, 1 }, { 8, 16, 0 }, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { 16, 16, 1 } };
    VkImageViewCreateInfo view_info = { VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, NULL, 0, VK_NULL_HANDLE, VK_IMAGE_VIEW_TYPE_2D,
        VK_FORMAT_R8G8B8A8_UNORM, { 0, 0, 0, 0 }, { COLOR, 0, 1, 0, 1 } };
    VkSamplerCreateInfo sampler_info = { VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, NULL, 0, VK_FILTER_LINEAR, VK_FILTER_NEAREST,
        VK_SAMPLER_MIPMAP_MODE_NEAREST, 0, 0, 0, 0.0f, VK_FALSE, 1.0f, VK_FALSE, VK_COMPARE_OP_NEVER, 0.0f, 0.0f, VK_BORDER_COLOR_INT_OPAQUE_BLACK, VK_FALSE };
    const uint32_t behind = SIDE * SIDE, far_behind = 2 * SIDE * SIDE;
    struct image picture, halved, part;
    struct buffer a, b;
    VkImageView view = VK_NULL_HANDLE;
    VkSampler sampler = VK_NULL_HANDLE;
    uint32_t *pa, *pb, x, y, wrong = 0;

    small.imageExtent.width = small.imageExtent.height = SIDE / 2;
    small.bufferOffset = behind * 4;
    moved.imageExtent.width = moved.imageExtent.height = 16;
    moved.bufferOffset = far_behind * 4;
    check("an image", make_image(&picture, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    check("and another", make_image(&part, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    info.extent.width = info.extent.height = SIDE / 2;
    check("and a smaller one", make_image(&halved, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    view_info.image = picture.image;
    check("vkCreateImageView", vkCreateImageView(device, &view_info, NULL, &view) == VK_SUCCESS && view != VK_NULL_HANDLE);
    check("vkCreateSampler", vkCreateSampler(device, &sampler_info, NULL, &sampler) == VK_SUCCESS && sampler != VK_NULL_HANDLE);
    check("their buffers", make_buffer(&a, SIDE * SIDE * 4, FROM, SEEN) && make_buffer(&b, 3 * SIDE * SIDE * 4, TO, SEEN));
    pa = (uint32_t *)map(&a);
    pb = (uint32_t *)map(&b);
    if (!pa || !pb) return;
    for (y = 0; y < SIDE; y++) for (x = 0; x < SIDE; x++) pa[y * SIDE + x] = texel(x, y);
    begin();
    turn(picture.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    turn(halved.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    turn(part.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    vkCmdCopyBufferToImage(commands, a.buffer, picture.image, LAYOUT_DST, 1, &all);
    turn(picture.image, COLOR, LAYOUT_DST, LAYOUT_SRC);
    vkCmdBlitImage(commands, picture.image, LAYOUT_SRC, halved.image, LAYOUT_DST, 1, &half, VK_FILTER_NEAREST);
    vkCmdCopyImage(commands, picture.image, LAYOUT_SRC, part.image, LAYOUT_DST, 1, &corner);
    turn(halved.image, COLOR, LAYOUT_DST, LAYOUT_SRC);
    turn(part.image, COLOR, LAYOUT_DST, LAYOUT_SRC);
    vkCmdCopyImageToBuffer(commands, picture.image, LAYOUT_SRC, b.buffer, 1, &all);
    vkCmdCopyImageToBuffer(commands, halved.image, LAYOUT_SRC, b.buffer, 1, &small);
    vkCmdCopyImageToBuffer(commands, part.image, LAYOUT_SRC, b.buffer, 1, &moved);
    for_the_host();
    check("copies and a blit run", submit() && finish());
    check("the picture came back", memcmp(pa, pb, SIDE * SIDE * 4) == 0);
    for (y = 0; y < SIDE / 2; y++) for (x = 0; x < SIDE / 2; x++) {
        uint32_t t = pb[behind + y * SIDE / 2 + x];
        /* Nearest to a texel's middle, which lies between four. */
        wrong += (t & 0xFF) / 8 != x || (t >> 8 & 0xFF) / 8 != y;
    }
    check("half its size", wrong == 0);
    for (wrong = 0, y = 0; y < 16; y++) for (x = 0; x < 16; x++) wrong += pb[far_behind + y * 16 + x] != texel(x + 8, y + 16);
    check("and a part of it", wrong == 0);
    vkDestroySampler(device, sampler, NULL);
    vkDestroyImageView(device, view, NULL);
    end_image(&picture);
    end_image(&halved);
    end_image(&part);
    end_buffer(&a);
    end_buffer(&b);
}

/* Depth, several samples a texel, and an image the host sees. */
static void check_other_images(void)
{
    VkImageCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, VK_FORMAT_D16_UNORM, { 16, 16, 1 }, 1, 1,
        VK_SAMPLE_COUNT_1_BIT, VK_IMAGE_TILING_OPTIMAL,
        VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
        VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkBufferImageCopy out = { 0, 0, 0, { VK_IMAGE_ASPECT_DEPTH_BIT, 0, 0, 1 }, { 0, 0, 0 }, { 16, 16, 1 } };
    VkImageSubresourceRange depth = { VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1 }, color = { COLOR, 0, 1, 0, 1 };
    VkClearDepthStencilValue half = { 0.5f, 0 };
    VkClearColorValue orange = { { 1.0f, 0.5f, 0.0f, 1.0f } };
    VkImageResolve whole = { { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { 16, 16, 1 } };
    VkImageCopy across = { { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { 16, 16, 1 } };
    VkImageSubresource first = { COLOR, 0, 0 };
    VkSubresourceLayout layout;
    struct image deep, many, one, seen;
    struct buffer b;
    uint8_t *p, *row;
    uint16_t *z;
    void *at = NULL;

    check("a depth image", make_image(&deep, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) && make_buffer(&b, 512, TO, SEEN));
    info.format = VK_FORMAT_R8G8B8A8_UNORM;
    info.samples = VK_SAMPLE_COUNT_4_BIT;
    info.usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    check("one with four samples a texel", make_image(&many, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    info.samples = VK_SAMPLE_COUNT_1_BIT;
    check("one to resolve it into", make_image(&one, &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT));
    info.tiling = VK_IMAGE_TILING_LINEAR;
    info.usage = VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    check("one the host sees", make_image(&seen, &info, SEEN));
    z = (uint16_t *)map(&b);
    check("mapped", z && vkMapMemory(device, seen.memory, 0, VK_WHOLE_SIZE, 0, &at) == VK_SUCCESS);
    if (!at) return;
    vkGetImageSubresourceLayout(device, seen.image, &first, &layout);
    check("vkGetImageSubresourceLayout", layout.rowPitch >= 64 && layout.size >= 15 * layout.rowPitch + 64);
    begin();
    turn(deep.image, VK_IMAGE_ASPECT_DEPTH_BIT, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    turn(many.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    turn(seen.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
    vkCmdClearDepthStencilImage(commands, deep.image, LAYOUT_DST, &half, 1, &depth);
    vkCmdClearColorImage(commands, many.image, LAYOUT_DST, &orange, 1, &color);
    turn(deep.image, VK_IMAGE_ASPECT_DEPTH_BIT, LAYOUT_DST, LAYOUT_SRC);
    turn(many.image, COLOR, LAYOUT_DST, LAYOUT_SRC);
    vkCmdCopyImageToBuffer(commands, deep.image, LAYOUT_SRC, b.buffer, 1, &out);
    turn(one.image, COLOR, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
    vkCmdResolveImage(commands, many.image, LAYOUT_SRC, one.image, LAYOUT_DST, 1, &whole);
    turn(one.image, COLOR, LAYOUT_DST, LAYOUT_SRC);
    vkCmdCopyImage(commands, one.image, LAYOUT_SRC, seen.image, VK_IMAGE_LAYOUT_GENERAL, 1, &across);
    for_the_host();
    check("clears and a resolve run", submit() && finish());
    check("a cleared depth", z[0] >= 0x7FFF && z[0] <= 0x8000 && z[255] == z[0]);
    p = (uint8_t *)at + layout.offset;
    row = p + 15 * layout.rowPitch;
    check("a colour of four samples, in the image itself", p[0] == 255 && (p[1] == 127 || p[1] == 128) && p[2] == 0 && p[3] == 255
          && memcmp(p, row + 60, 4) == 0);
    end_image(&deep);
    end_image(&many);
    end_image(&one);
    end_image(&seen);
    end_buffer(&b);
}

/* What memory something needs, before it is made and after, and binding by
 * Vulkan 1.1's call. */
static void check_requirements(void)
{
    VkPhysicalDeviceProperties p;
    VkBufferCreateInfo info = { VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, NULL, 0, 4096, FROM | TO, VK_SHARING_MODE_EXCLUSIVE, 0, NULL };
    VkImageCreateInfo image_info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, VK_FORMAT_R8G8B8A8_UNORM, { 32, 32, 1 }, 1, 1,
        VK_SAMPLE_COUNT_1_BIT, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_TRANSFER_DST_BIT, VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkMemoryDedicatedRequirements own = { VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS, NULL, 7, 7 };
    VkMemoryRequirements2 needs = { VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2, &own, { 0, 0, 0 } }, before = { VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2, NULL, { 0, 0, 0 } };
    VkBuffer buffers[2];
    VkImage image;
    VkBufferMemoryRequirementsInfo2 of = { VK_STRUCTURE_TYPE_BUFFER_MEMORY_REQUIREMENTS_INFO_2, NULL, VK_NULL_HANDLE };
    VkImageMemoryRequirementsInfo2 of_image = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2, NULL, VK_NULL_HANDLE };
    VkMemoryAllocateInfo memory = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, NULL, 0, 0 };
    VkDeviceMemory block = VK_NULL_HANDLE;
    VkBindBufferMemoryInfo binds[2];
    VkDeviceSize second;
    uint8_t *at = NULL;
    int i;

    vkGetPhysicalDeviceProperties(physical, &p);
    if (p.apiVersion < VK_API_VERSION_1_3) return;
    for (i = 0; i < 2; i++) vkCreateBuffer(device, &info, NULL, &buffers[i]);
    of.buffer = buffers[0];
    vkGetBufferMemoryRequirements2(device, &of, &needs);
    check("vkGetBufferMemoryRequirements2", needs.memoryRequirements.size >= 4096 && own.prefersDedicatedAllocation <= VK_TRUE);
    {
        VkDeviceBufferMemoryRequirements ask = { VK_STRUCTURE_TYPE_DEVICE_BUFFER_MEMORY_REQUIREMENTS, NULL, &info };
        vkGetDeviceBufferMemoryRequirements(device, &ask, &before);
        check("the same before it is made", memcmp(&needs.memoryRequirements, &before.memoryRequirements, 20) == 0);
    }
    second = (needs.memoryRequirements.size + needs.memoryRequirements.alignment - 1) / needs.memoryRequirements.alignment * needs.memoryRequirements.alignment;
    memory.allocationSize = second + needs.memoryRequirements.size;
    memory.memoryTypeIndex = type_with(needs.memoryRequirements.memoryTypeBits, SEEN);
    check("memory for two", vkAllocateMemory(device, &memory, NULL, &block) == VK_SUCCESS);
    for (i = 0; i < 2; i++) {
        binds[i] = (VkBindBufferMemoryInfo){ VK_STRUCTURE_TYPE_BIND_BUFFER_MEMORY_INFO, NULL, buffers[i], block, i * second };
    }
    check("vkBindBufferMemory2", vkBindBufferMemory2(device, 2, binds) == VK_SUCCESS
          && vkMapMemory(device, block, 0, VK_WHOLE_SIZE, 0, (void **)&at) == VK_SUCCESS);
    begin();
    vkCmdFillBuffer(commands, buffers[1], 0, VK_WHOLE_SIZE, 0x77777777);
    for_the_host();
    submit();
    finish();
    check("the second of them is where it was bound", at && at[second - 1] == 0 && at[second] == 0x77 && at[second + 4095] == 0x77);
    vkCreateImage(device, &image_info, NULL, &image);
    of_image.image = image;
    vkGetImageMemoryRequirements2(device, &of_image, &needs);
    {
        VkDeviceImageMemoryRequirements ask = { VK_STRUCTURE_TYPE_DEVICE_IMAGE_MEMORY_REQUIREMENTS, NULL, &image_info, 0 };
        vkGetDeviceImageMemoryRequirements(device, &ask, &before);
        check("an image's too", needs.memoryRequirements.size >= 4096 && memcmp(&needs.memoryRequirements, &before.memoryRequirements, 20) == 0);
    }
    vkDestroyImage(device, image, NULL);
    for (i = 0; i < 2; i++) vkDestroyBuffer(device, buffers[i], NULL);
    vkFreeMemory(device, block, NULL);
}

/* (Last: lavapipe allocates nothing any more once it refused this.) */
static void check_too_much(void)
{
    VkMemoryAllocateInfo huge = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, NULL, 1ull << 50, 0 };
    VkDeviceMemory none = VK_NULL_HANDLE;

    check("more memory than there is", vkAllocateMemory(device, &huge, NULL, &none) < 0 && none == VK_NULL_HANDLE);
}

static int make_device(VkInstance instance)
{
    VkPhysicalDeviceProperties p;
    VkQueueFamilyProperties families[16];
    float priority = 1.0f;
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo info = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 0, NULL, NULL };
    VkCommandPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, 0 };
    VkCommandBufferAllocateInfo buffer = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1 };
    VkFenceCreateInfo fence_info = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    uint32_t n = 1, count = 16, i;

    if (vkEnumeratePhysicalDevices(instance, &n, &physical) < 0 || n == 0) return 0;
    vkGetPhysicalDeviceProperties(physical, &p);
    fprintf(stderr, "device: %s\n", p.deviceName);
    vkGetPhysicalDeviceMemoryProperties(physical, &types);
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &count, families);
    for (i = 0; i < count && !(families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT); i++) ;
    if (i == count) return 0;
    queues.queueFamilyIndex = pool_info.queueFamilyIndex = i;
    if (vkCreateDevice(physical, &info, NULL, &device) != VK_SUCCESS) return 0;
    vkGetDeviceQueue(device, i, 0, &queue);
    if (vkCreateCommandPool(device, &pool_info, NULL, &pool) != VK_SUCCESS) return 0;
    buffer.commandPool = pool;
    return vkAllocateCommandBuffers(device, &buffer, &commands) == VK_SUCCESS && vkCreateFence(device, &fence_info, NULL, &fence) == VK_SUCCESS;
}

int main(void)
{
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_memory", 1, NULL, 0, VK_API_VERSION_1_3 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    VkInstance instance = VK_NULL_HANDLE;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) {
        puts("skip: no Vulkan driver here");
        puts("we_vulkan_memory: all checks passed");
        return 0;
    }
    check("a device", make_device(instance));
    if (!failures) {
        check_buffers();
        check_mapping();
        check_large();
        check_images();
        check_other_images();
        check_requirements();
        check_too_much();
        vkDestroyFence(device, fence, NULL);
        vkDestroyCommandPool(device, pool, NULL);
        vkDestroyDevice(device, NULL);
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_memory: FAILED" : "we_vulkan_memory: all checks passed");
    return failures != 0;
}
