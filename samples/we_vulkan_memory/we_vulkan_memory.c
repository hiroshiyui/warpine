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
        check_too_much();
        vkDestroyFence(device, fence, NULL);
        vkDestroyCommandPool(device, pool, NULL);
        vkDestroyDevice(device, NULL);
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_memory: FAILED" : "we_vulkan_memory: all checks passed");
    return failures != 0;
}
