/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_test - Vulkan from a WE program (ADR-0217): the calls go to the
 * program's graphics process, which runs them on the host's driver. Every
 * line says ok or FAIL; without a driver (or with WARPINE_GPU=off) the
 * first says so and the program ends well.
 *
 * `we_vulkan_test lost` waits for the graphics process to end (someone has
 * to end it): its device is lost, what it had is no use any more, and a new
 * instance works, with a new process.
 * `we_vulkan_test crash` has the driver crash itself, by a null pointer. */

#define INCL_DOS
#include <os2.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>

static int failures;

static void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) failures++;
}

/* What needs no driver: lists by two calls, functions by name. */
static void check_lists(void)
{
    uint32_t n = 77;
    VkInstance none = VK_NULL_HANDLE;

    check("no layers", vkEnumerateInstanceLayerProperties(&n, NULL) == VK_SUCCESS && n == 0);
    check("there is no layer to ask", vkEnumerateInstanceExtensionProperties("VK_LAYER_x", &n, NULL) == VK_ERROR_LAYER_NOT_PRESENT);
    check("vkGetInstanceProcAddr gives what a program links",
          vkGetInstanceProcAddr(none, "vkCreateInstance") == (PFN_vkVoidFunction)vkCreateInstance);
    check("and without an instance nothing that needs one", vkGetInstanceProcAddr(none, "vkCreateDevice") == NULL);
}

static VkInstance make_instance(void)
{
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_test", 1, NULL, 0, VK_API_VERSION_1_1 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    const char *unknown[] = { "VK_EXT_no_such_thing" };
    VkInstance instance = VK_NULL_HANDLE;
    VkResult r = vkCreateInstance(&info, NULL, &instance);
    VkInstance other;

    if (r == VK_ERROR_INITIALIZATION_FAILED || r == VK_ERROR_INCOMPATIBLE_DRIVER) return VK_NULL_HANDLE;
    check("vkCreateInstance", r == VK_SUCCESS && instance != VK_NULL_HANDLE);
    info.enabledExtensionCount = 1;
    info.ppEnabledExtensionNames = unknown;
    check("an unknown extension is refused", vkCreateInstance(&info, NULL, &other) == VK_ERROR_EXTENSION_NOT_PRESENT);
    info.enabledExtensionCount = 0;
    info.enabledLayerCount = 1;
    info.ppEnabledLayerNames = unknown;
    check("and a layer", vkCreateInstance(&info, NULL, &other) == VK_ERROR_LAYER_NOT_PRESENT);
    return instance;
}

/* The first device, and a queue family of it that draws. */
static VkPhysicalDevice find_device(VkInstance instance, uint32_t *family)
{
    VkPhysicalDevice list[8], again[8];
    VkPhysicalDeviceProperties p;
    VkPhysicalDeviceMemoryProperties m;
    VkPhysicalDeviceFeatures f;
    VkFormatProperties format;
    VkQueueFamilyProperties families[16];
    uint32_t n = 0, few = 0, i;

    check("vkEnumeratePhysicalDevices counts them", vkEnumeratePhysicalDevices(instance, &n, NULL) == VK_SUCCESS && n > 0);
    if (n == 0) return VK_NULL_HANDLE;
    check("and with room for none says so", vkEnumeratePhysicalDevices(instance, &few, list) == VK_INCOMPLETE && few == 0);
    n = 8;
    check("vkEnumeratePhysicalDevices lists them", vkEnumeratePhysicalDevices(instance, &n, list) >= 0 && list[0] != VK_NULL_HANDLE);
    few = 8;
    vkEnumeratePhysicalDevices(instance, &few, again);
    check("the same ones each time", few == n && memcmp(list, again, n * sizeof list[0]) == 0);

    memset(&p, 0, sizeof p);
    vkGetPhysicalDeviceProperties(list[0], &p);
    fprintf(stderr, "device: %s\n", p.deviceName);
    check("vkGetPhysicalDeviceProperties", p.deviceName[0] != '\0' && p.limits.maxImageDimension2D >= 4096);
    check("no newer than Vulkan 1.3", p.apiVersion >= VK_API_VERSION_1_0 && p.apiVersion < VK_MAKE_API_VERSION(0, 1, 4, 0));
    vkGetPhysicalDeviceMemoryProperties(list[0], &m);
    check("vkGetPhysicalDeviceMemoryProperties", m.memoryHeapCount > 0 && m.memoryHeaps[0].size > 0);
    memset(&f, 0xFF, sizeof f);
    vkGetPhysicalDeviceFeatures(list[0], &f);
    check("vkGetPhysicalDeviceFeatures", f.robustBufferAccess <= VK_TRUE && f.inheritedQueries <= VK_TRUE);
    vkGetPhysicalDeviceFormatProperties(list[0], VK_FORMAT_B8G8R8A8_UNORM, &format);
    check("vkGetPhysicalDeviceFormatProperties", (format.optimalTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT) != 0);

    n = 16;
    vkGetPhysicalDeviceQueueFamilyProperties(list[0], &n, families);
    for (i = 0; i < n && !(families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT); i++) ;
    check("a queue family that draws", i < n);
    *family = i;
    return i < n ? list[0] : VK_NULL_HANDLE;
}

/* The queries of Vulkan 1.1 and later: a structure is filled in with those
 * that extend it, and nothing else of the program's changes. */
static void check_queries(VkPhysicalDevice physical, uint32_t family)
{
    struct { VkStructureType sType; void *pNext; uint32_t left[4]; } unknown = { (VkStructureType)0x7FFF0000, NULL, { 1, 2, 3, 4 } };
    VkPhysicalDeviceIDProperties id = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ID_PROPERTIES, &unknown, { 0 }, { 0 }, { 0 }, 0, 0 };
    VkPhysicalDeviceProperties2 p2 = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, &id, { 0 } };
    VkPhysicalDevice16BitStorageFeatures storage = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES, NULL, 7, 7, 7, 7 };
    VkPhysicalDeviceFeatures2 f2 = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &storage, { 0 } };
    VkPhysicalDeviceMemoryProperties2 m2 = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2, NULL, { 0 } };
    VkFormatProperties2 format2 = { VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2, NULL, { 0 } };
    VkPhysicalDeviceImageFormatInfo2 info = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2, NULL, VK_FORMAT_R8G8B8A8_UNORM,
                                              VK_IMAGE_TYPE_2D, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_TRANSFER_DST_BIT, 0 };
    VkImageFormatProperties2 image2 = { VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2, NULL, { { 0 }, 0, 0, 0, 0 } };
    VkQueueFamilyProperties2 families[16];
    VkPhysicalDeviceProperties p;
    VkPhysicalDeviceFeatures f;
    VkPhysicalDeviceMemoryProperties m;
    VkQueueFamilyProperties old[16];
    VkFormatProperties format;
    VkImageFormatProperties image;
    uint32_t n = 0, many = 16, i;

    vkGetPhysicalDeviceProperties(physical, &p);
    if (p.apiVersion < VK_API_VERSION_1_1) return;
    vkGetPhysicalDeviceProperties2(physical, &p2);
    check("vkGetPhysicalDeviceProperties2 says the same", strcmp(p.deviceName, p2.properties.deviceName) == 0 && p.apiVersion == p2.properties.apiVersion
          && p.limits.nonCoherentAtomSize == p2.properties.limits.nonCoherentAtomSize && p2.pNext == &id);
    check("and fills in what extends it", id.deviceLUIDValid <= VK_TRUE && memcmp(id.deviceUUID, id.driverUUID, VK_UUID_SIZE) != 0
          && id.pNext == &unknown);
    check("but nothing it does not know", unknown.pNext == NULL && unknown.left[0] == 1 && unknown.left[3] == 4);
    vkGetPhysicalDeviceFeatures(physical, &f);
    vkGetPhysicalDeviceFeatures2(physical, &f2);
    check("vkGetPhysicalDeviceFeatures2", memcmp(&f, &f2.features, sizeof f) == 0 && storage.storageBuffer16BitAccess <= VK_TRUE);
    check("no sparse resources, whose calls are not there", !f.sparseBinding && vkGetInstanceProcAddr(NULL, "vkQueueBindSparse") == NULL);
    vkGetPhysicalDeviceMemoryProperties(physical, &m);
    vkGetPhysicalDeviceMemoryProperties2(physical, &m2);
    check("vkGetPhysicalDeviceMemoryProperties2", m.memoryTypeCount == m2.memoryProperties.memoryTypeCount
          && memcmp(m.memoryTypes, m2.memoryProperties.memoryTypes, m.memoryTypeCount * sizeof m.memoryTypes[0]) == 0);
    vkGetPhysicalDeviceFormatProperties(physical, VK_FORMAT_R8G8B8A8_UNORM, &format);
    vkGetPhysicalDeviceFormatProperties2(physical, VK_FORMAT_R8G8B8A8_UNORM, &format2);
    check("vkGetPhysicalDeviceFormatProperties2", memcmp(&format, &format2.formatProperties, sizeof format) == 0);
    check("vkGetPhysicalDeviceImageFormatProperties", vkGetPhysicalDeviceImageFormatProperties(physical, info.format, info.type,
              info.tiling, info.usage, 0, &image) == VK_SUCCESS && image.maxExtent.width >= 4096);
    check("and its second", vkGetPhysicalDeviceImageFormatProperties2(physical, &info, &image2) == VK_SUCCESS
          && memcmp(&image, &image2.imageFormatProperties, sizeof image) == 0);
    for (i = 0; i < 16; i++) { families[i].sType = VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2; families[i].pNext = NULL; }
    vkGetPhysicalDeviceQueueFamilyProperties2(physical, &n, NULL);
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &many, old);
    check("vkGetPhysicalDeviceQueueFamilyProperties2 counts", n > family && n == many);
    families[n].queueFamilyProperties.queueCount = 4711;
    many = 16;
    vkGetPhysicalDeviceQueueFamilyProperties2(physical, &many, families);
    check("and lists", many == n && memcmp(&families[family].queueFamilyProperties, &old[family], sizeof old[0]) == 0);
    check("no more than there are", families[n].queueFamilyProperties.queueCount == 4711);
}

/* A queue runs a command buffer and signals a fence. */
static void check_queue(VkPhysicalDevice physical, uint32_t family)
{
    float priority = 1.0f;
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, family, 1, &priority };
    VkDeviceCreateInfo info = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 0, NULL, NULL };
    VkCommandPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL,
                                          VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, family };
    VkCommandBufferAllocateInfo buffers_info = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, VK_NULL_HANDLE,
                                                 VK_COMMAND_BUFFER_LEVEL_PRIMARY, 2 };
    VkCommandBufferBeginInfo begin = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, 0, NULL };
    VkFenceCreateInfo fence_info = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    VkSemaphoreCreateInfo semaphore_info = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, NULL, 0 };
    VkMemoryBarrier barrier = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT };
    VkPipelineStageFlags stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE, same = VK_NULL_HANDLE;
    VkCommandPool pool;
    VkCommandBuffer buffers[2] = { VK_NULL_HANDLE, VK_NULL_HANDLE };
    VkSemaphore semaphore;
    VkFence fence;
    VkSubmitInfo submits[2];
    int i, ok = 1;

    check("vkCreateDevice", vkCreateDevice(physical, &info, NULL, &device) == VK_SUCCESS && device != VK_NULL_HANDLE);
    if (device == VK_NULL_HANDLE) return;
    vkGetDeviceQueue(device, family, 0, &queue);
    vkGetDeviceQueue(device, family, 0, &same);
    check("vkGetDeviceQueue", queue != VK_NULL_HANDLE && queue == same);
    check("vkCreateCommandPool", vkCreateCommandPool(device, &pool_info, NULL, &pool) == VK_SUCCESS);
    buffers_info.commandPool = pool;
    check("vkAllocateCommandBuffers", vkAllocateCommandBuffers(device, &buffers_info, buffers) == VK_SUCCESS
          && buffers[0] != VK_NULL_HANDLE && buffers[1] != VK_NULL_HANDLE && buffers[0] != buffers[1]);
    check("vkCreateFence", vkCreateFence(device, &fence_info, NULL, &fence) == VK_SUCCESS);
    check("vkCreateSemaphore", vkCreateSemaphore(device, &semaphore_info, NULL, &semaphore) == VK_SUCCESS);
    check("the fence is not signalled", vkGetFenceStatus(device, fence) == VK_NOT_READY);
    check("and a wait for it ends in time", vkWaitForFences(device, 1, &fence, VK_TRUE, 20000000) == VK_TIMEOUT);

    for (i = 0; i < 2; i++) {
        ok = ok && vkBeginCommandBuffer(buffers[i], &begin) == VK_SUCCESS;
        vkCmdPipelineBarrier(buffers[i], VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 1, &barrier, 0, NULL, 0, NULL);
        ok = ok && vkEndCommandBuffer(buffers[i]) == VK_SUCCESS;
    }
    check("two command buffers recorded", ok);
    /* The second waits for the first. */
    memset(submits, 0, sizeof submits);
    submits[0].sType = submits[1].sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    submits[0].commandBufferCount = submits[1].commandBufferCount = 1;
    submits[0].pCommandBuffers = &buffers[0];
    submits[1].pCommandBuffers = &buffers[1];
    submits[0].signalSemaphoreCount = submits[1].waitSemaphoreCount = 1;
    submits[0].pSignalSemaphores = submits[1].pWaitSemaphores = &semaphore;
    submits[1].pWaitDstStageMask = &stage;
    check("vkQueueSubmit", vkQueueSubmit(queue, 2, submits, fence) == VK_SUCCESS);
    check("vkWaitForFences", vkWaitForFences(device, 1, &fence, VK_TRUE, UINT64_MAX) == VK_SUCCESS);
    check("vkResetFences", vkResetFences(device, 1, &fence) == VK_SUCCESS && vkGetFenceStatus(device, fence) == VK_NOT_READY);
    check("vkQueueWaitIdle", vkQueueWaitIdle(queue) == VK_SUCCESS);
    vkDestroySemaphore(device, semaphore, NULL);
    vkDestroyFence(device, fence, NULL);
    vkDestroyFence(device, VK_NULL_HANDLE, NULL);
    vkFreeCommandBuffers(device, pool, 1, buffers);
    check("vkResetCommandPool", vkResetCommandPool(device, pool, 0) == VK_SUCCESS);
    vkDestroyCommandPool(device, pool, NULL);
    check("vkDeviceWaitIdle", vkDeviceWaitIdle(device) == VK_SUCCESS);
    vkDestroyDevice(device, NULL);
}

/* The device is lost under the program; then as if nothing had been. */
static void check_lost(void)
{
    float priority = 1.0f;
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo info = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 0, NULL, NULL };
    VkFenceCreateInfo fence_info = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    VkInstance instance = make_instance();
    VkPhysicalDevice physical;
    VkDevice device = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
    uint32_t n = 1;
    VkResult r;

    if (instance == VK_NULL_HANDLE) return;
    vkEnumeratePhysicalDevices(instance, &n, &physical);
    check("a device to lose", vkCreateDevice(physical, &info, NULL, &device) == VK_SUCCESS
          && vkCreateFence(device, &fence_info, NULL, &fence) == VK_SUCCESS);
    puts("waiting to lose it");
    fflush(stdout);
    r = vkWaitForFences(device, 1, &fence, VK_TRUE, 20000000000ull);
    check("a wait under way hears that the device is lost", r == VK_ERROR_DEVICE_LOST);
    check("and so does each call after it", vkDeviceWaitIdle(device) == VK_ERROR_DEVICE_LOST);
    instance = make_instance();
    check("a new instance is none of the old handles", instance != VK_NULL_HANDLE && (uintptr_t)instance > (uintptr_t)fence);
    check("the old device stays lost", vkDeviceWaitIdle(device) == VK_ERROR_DEVICE_LOST);
    vkDestroyDevice(device, NULL);
}

/* A null pointer Vulkan does not allow: the driver's crash is not ours. */
static void check_crash(void)
{
    float priority = 1.0f;
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo info = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 0, NULL, NULL };
    VkInstance instance = make_instance();
    VkPhysicalDevice physical;
    VkDevice device = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
    uint32_t n = 1;

    if (instance == VK_NULL_HANDLE) return;
    vkEnumeratePhysicalDevices(instance, &n, &physical);
    check("a device to crash", vkCreateDevice(physical, &info, NULL, &device) == VK_SUCCESS);
    check("a driver that crashes is a lost device", vkCreateFence(device, NULL, NULL, &fence) == VK_ERROR_DEVICE_LOST);
}

int main(int argc, char **argv)
{
    VkInstance instance;
    VkPhysicalDevice physical;
    uint32_t family = 0;

    if (argc > 1 && strcmp(argv[1], "lost") == 0) check_lost();
    if (argc > 1 && strcmp(argv[1], "crash") == 0) check_crash();
    check_lists();
    instance = make_instance();
    if (instance == VK_NULL_HANDLE) {
        puts("skip: no Vulkan driver here");
    } else {
        physical = find_device(instance, &family);
        if (physical != VK_NULL_HANDLE) {
            check_queries(physical, family);
            check_queue(physical, family);
        }
        vkDestroyInstance(instance, NULL);
    }
    puts(failures ? "we_vulkan_test: FAILED" : "we_vulkan_test: all checks passed");
    return failures != 0;
}
