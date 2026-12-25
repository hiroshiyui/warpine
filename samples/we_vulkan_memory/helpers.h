/* SPDX-License-Identifier: GPL-3.0-or-later */
/* helpers.h - a device with a queue, a command buffer and a fence, buffers
 * and images: for we_vulkan_memory and we_vulkan_sync. */

#ifndef WE_VULKAN_HELPERS_H
#define WE_VULKAN_HELPERS_H

#define KB 1024u
#define MB (1024u * KB)
#define SECOND 1000000000ull

/* (No sample needs all of them.) */
#define HELPER static __attribute__((unused))

static int failures;
static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static VkCommandPool pool;
static VkCommandBuffer commands;
static VkFence fence;
static VkPhysicalDeviceMemoryProperties types;

HELPER void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) failures++;
}

HELPER ULONG now(void)
{
    ULONG ms = 0;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof ms);
    return ms;
}

/* A memory type of `bits` with all of `flags`; UINT32_MAX for none. */
HELPER uint32_t type_with(uint32_t bits, VkMemoryPropertyFlags flags)
{
    uint32_t i;
    for (i = 0; i < types.memoryTypeCount; i++)
        if ((bits >> i & 1) && (types.memoryTypes[i].propertyFlags & flags) == flags) return i;
    return UINT32_MAX;
}

HELPER int begin(void)
{
    VkCommandBufferBeginInfo info = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL };
    return vkBeginCommandBuffer(commands, &info) == VK_SUCCESS;
}

HELPER int submit(void)
{
    VkSubmitInfo info = { VK_STRUCTURE_TYPE_SUBMIT_INFO, NULL, 0, NULL, NULL, 1, &commands, 0, NULL };
    return vkEndCommandBuffer(commands) == VK_SUCCESS && vkResetFences(device, 1, &fence) == VK_SUCCESS
        && vkQueueSubmit(queue, 1, &info, fence) == VK_SUCCESS;
}

HELPER int finish(void) { return vkWaitForFences(device, 1, &fence, VK_TRUE, 10 * SECOND) == VK_SUCCESS; }

/* What transfers wrote is for the host to read. */
HELPER void for_the_host(void)
{
    VkMemoryBarrier barrier = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &barrier, 0, NULL, 0, NULL);
}

struct buffer { VkBuffer buffer; VkDeviceMemory memory; };

HELPER int make_buffer(struct buffer *b, VkDeviceSize size, VkBufferUsageFlags usage, VkMemoryPropertyFlags flags)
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

HELPER void end_buffer(struct buffer *b)
{
    vkDestroyBuffer(device, b->buffer, NULL);
    vkFreeMemory(device, b->memory, NULL);
}

HELPER uint8_t *map(const struct buffer *b)
{
    void *at = NULL;
    return vkMapMemory(device, b->memory, 0, VK_WHOLE_SIZE, 0, &at) == VK_SUCCESS ? at : NULL;
}

#define SEEN (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)
#define FROM VK_BUFFER_USAGE_TRANSFER_SRC_BIT
#define TO VK_BUFFER_USAGE_TRANSFER_DST_BIT

struct image { VkImage image; VkDeviceMemory memory; };

HELPER int make_image(struct image *m, const VkImageCreateInfo *info, VkMemoryPropertyFlags flags)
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

HELPER void end_image(struct image *m)
{
    vkDestroyImage(device, m->image, NULL);
    vkFreeMemory(device, m->memory, NULL);
}

#define COLOR VK_IMAGE_ASPECT_COLOR_BIT
#define LAYOUT_SRC VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
#define LAYOUT_DST VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL

/* A device of the first there is, and what every check uses. `next`:
 * structures of features, filled in with what it has, all of it enabled. */
HELPER int make_device(VkInstance instance, void *next)
{
    VkPhysicalDeviceProperties p;
    VkQueueFamilyProperties families[16];
    float priority = 1.0f;
    VkPhysicalDeviceFeatures2 features = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, next, { 0 } };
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
    if (next) {
        if (p.apiVersion < VK_API_VERSION_1_3) return 0;
        vkGetPhysicalDeviceFeatures2(physical, &features);
        memset(&features.features, 0, sizeof features.features);
        info.pNext = &features;
    }
    if (vkCreateDevice(physical, &info, NULL, &device) != VK_SUCCESS) return 0;
    vkGetDeviceQueue(device, i, 0, &queue);
    if (vkCreateCommandPool(device, &pool_info, NULL, &pool) != VK_SUCCESS) return 0;
    buffer.commandPool = pool;
    return vkAllocateCommandBuffers(device, &buffer, &commands) == VK_SUCCESS && vkCreateFence(device, &fence_info, NULL, &fence) == VK_SUCCESS;
}

HELPER void end_device(void)
{
    vkDestroyFence(device, fence, NULL);
    vkDestroyCommandPool(device, pool, NULL);
    vkDestroyDevice(device, NULL);
}

#endif
