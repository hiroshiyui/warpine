/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_window - a WE program that draws into its window with Vulkan
 * (ADR-0217): VK_WRP_pm_surface makes a surface of the client window, a
 * swapchain on it is cleared and presented FRAMES times, its colour going
 * from red to green; then the window gets another size, which the next
 * present reports, and a new swapchain takes over, cleared orange. Checks
 * print ok / FAIL lines; the window stays until it is closed. */

#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <wrpvk.h>

#define FRAMES 30
#define MAX_IMAGES 8

static int failures;
static HWND client;
static VkInstance instance;
static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static VkSurfaceKHR surface;
static VkCommandPool pool;
static VkCommandBuffer commands;
static VkSemaphore taken, drawn;
static VkBool32 timelines;
static VkFence done;
static VkSwapchainKHR swapchain;
static VkExtent2D extent;
static VkImage images[MAX_IMAGES];

static void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) failures++;
}

/* An instance, a device with a queue that draws into the window, and what a
 * frame needs. 0 when there is no driver. */
static int start(void)
{
    static const char *surface_names[] = { VK_KHR_SURFACE_EXTENSION_NAME, VK_WRP_PM_SURFACE_EXTENSION_NAME };
    static const char *swapchain_names[] = { VK_KHR_SWAPCHAIN_EXTENSION_NAME };
    static const float priority = 1.0f;
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_window", 1, NULL, 0, VK_API_VERSION_1_2 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 2, surface_names };
    VkPhysicalDeviceTimelineSemaphoreFeatures timeline = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES, NULL, VK_FALSE };
    VkPhysicalDeviceFeatures2 features = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &timeline, { 0 } };
    VkPhysicalDeviceProperties p;
    VkPMSurfaceCreateInfoWRP window = { VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP, NULL, 0, 0x7FFFFFFF };
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo of = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 1, swapchain_names, NULL };
    VkCommandPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, 0 };
    VkCommandBufferAllocateInfo buffers = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1 };
    VkSemaphoreCreateInfo semaphore = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, NULL, 0 };
    VkFenceCreateInfo fence = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    VkExtensionProperties known[8];
    VkQueueFamilyProperties families[16];
    VkBool32 can = VK_FALSE;
    uint32_t n = 8, family;
    VkResult r = vkCreateInstance(&info, NULL, &instance);

    if (r == VK_ERROR_INITIALIZATION_FAILED || r == VK_ERROR_INCOMPATIBLE_DRIVER) return 0;
    check("vkCreateInstance with VK_WRP_pm_surface", r == VK_SUCCESS);
    if (r != VK_SUCCESS) return 0;
    check("the instance's extensions are listed", vkEnumerateInstanceExtensionProperties(NULL, &n, known) == VK_SUCCESS && n == 2
          && strcmp(known[1].extensionName, VK_WRP_PM_SURFACE_EXTENSION_NAME) == 0);
    check("vkCreatePMSurfaceWRP of no window fails", vkCreatePMSurfaceWRP(instance, &window, NULL, &surface) == VK_ERROR_INITIALIZATION_FAILED);
    window.hwnd = client;
    check("vkCreatePMSurfaceWRP", vkCreatePMSurfaceWRP(instance, &window, NULL, &surface) == VK_SUCCESS && surface != VK_NULL_HANDLE);
    check("vkCreatePMSurfaceWRP by its name", vkGetInstanceProcAddr(instance, "vkCreatePMSurfaceWRP") == (PFN_vkVoidFunction)vkCreatePMSurfaceWRP);

    n = 1;
    check("a device", vkEnumeratePhysicalDevices(instance, &n, &physical) >= 0 && n == 1);
    n = 8;
    check("the device's extensions are listed", vkEnumerateDeviceExtensionProperties(physical, NULL, &n, known) == VK_SUCCESS && n == 1
          && strcmp(known[0].extensionName, VK_KHR_SWAPCHAIN_EXTENSION_NAME) == 0);
    n = 16;
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &n, families);
    for (family = 0; family < n; family++) {
        if (!(families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT)) continue;
        if (vkGetPhysicalDeviceSurfaceSupportKHR(physical, family, surface, &can) == VK_SUCCESS && can) break;
    }
    check("a queue family that draws and presents", family < n);
    vkGetPhysicalDeviceProperties(physical, &p);
    if (p.apiVersion >= VK_API_VERSION_1_2) {
        vkGetPhysicalDeviceFeatures2(physical, &features);
        timelines = timeline.timelineSemaphore;
        of.pNext = &timeline;
    }
    queues.queueFamilyIndex = pool_info.queueFamilyIndex = family;
    check("vkCreateDevice with VK_KHR_swapchain", vkCreateDevice(physical, &of, NULL, &device) == VK_SUCCESS);
    vkGetDeviceQueue(device, family, 0, &queue);
    check("what a frame needs", vkCreateCommandPool(device, &pool_info, NULL, &pool) == VK_SUCCESS
          && (buffers.commandPool = pool, vkAllocateCommandBuffers(device, &buffers, &commands)) == VK_SUCCESS
          && vkCreateSemaphore(device, &semaphore, NULL, &taken) == VK_SUCCESS
          && vkCreateSemaphore(device, &semaphore, NULL, &drawn) == VK_SUCCESS
          && vkCreateFence(device, &fence, NULL, &done) == VK_SUCCESS);
    return failures == 0;
}

/* A swapchain of the window's size, which takes over from the last one. */
static int make_swapchain(void)
{
    VkSurfaceCapabilitiesKHR can;
    VkSurfaceFormatKHR formats[4];
    VkPresentModeKHR modes[4];
    VkSwapchainCreateInfoKHR info = { .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR };
    VkSwapchainKHR old = swapchain, none = VK_NULL_HANDLE;
    RECTL rcl;
    uint32_t n = 4, few = 1;

    memset(&can, 0, sizeof can);
    check("vkGetPhysicalDeviceSurfaceCapabilitiesKHR", vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physical, surface, &can) == VK_SUCCESS);
    WinQueryWindowRect(client, &rcl);
    check("the surface has the window's size", can.currentExtent.width == (uint32_t)rcl.xRight && can.currentExtent.height == (uint32_t)rcl.yTop);
    check("vkGetPhysicalDeviceSurfaceFormatsKHR", vkGetPhysicalDeviceSurfaceFormatsKHR(physical, surface, &n, formats) == VK_SUCCESS
          && n >= 1 && formats[0].format == VK_FORMAT_B8G8R8A8_UNORM);
    n = 4;
    check("vkGetPhysicalDeviceSurfacePresentModesKHR", vkGetPhysicalDeviceSurfacePresentModesKHR(physical, surface, &n, modes) == VK_SUCCESS
          && n >= 1 && modes[0] == VK_PRESENT_MODE_FIFO_KHR);
    info.surface = surface;
    info.minImageCount = 3;
    info.imageFormat = formats[0].format;
    info.imageColorSpace = formats[0].colorSpace;
    info.imageExtent = extent = can.currentExtent;
    info.imageArrayLayers = 1;
    info.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    info.preTransform = can.currentTransform;
    info.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    info.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    info.clipped = VK_TRUE;
    info.oldSwapchain = old;
    check("vkCreateSwapchainKHR", vkCreateSwapchainKHR(device, &info, NULL, &swapchain) == VK_SUCCESS && swapchain != none);
    if (old != none) vkDestroySwapchainKHR(device, old, NULL);
    check("vkGetSwapchainImagesKHR counts them", vkGetSwapchainImagesKHR(device, swapchain, &n, NULL) == VK_SUCCESS && n == 3);
    check("with less room it says so", vkGetSwapchainImagesKHR(device, swapchain, &few, images) == VK_INCOMPLETE && few == 1);
    check("vkGetSwapchainImagesKHR", vkGetSwapchainImagesKHR(device, swapchain, &n, images) == VK_SUCCESS
          && images[0] != VK_NULL_HANDLE && images[0] != images[1] && images[1] != images[2]);
    return failures == 0;
}

/* Clear the next image and present it: what vkQueuePresentKHR says. */
static VkSemaphore later; /* if there is one: holds up the queue until the next frame is presented */

static VkResult draw(float r, float g, float b)
{
    VkCommandBufferBeginInfo begin = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL };
    VkImageSubresourceRange whole = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 };
    VkImageMemoryBarrier barrier = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, 0, VK_ACCESS_TRANSFER_WRITE_BIT,
                                     VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                                     VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, VK_NULL_HANDLE, whole };
    VkPipelineStageFlags stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
    VkSubmitInfo submit = { VK_STRUCTURE_TYPE_SUBMIT_INFO, NULL, 1, &taken, &stage, 1, &commands, 1, &drawn };
    VkClearColorValue colour = { { r, g, b, 1.0f } };
    uint64_t value = 1;
    VkTimelineSemaphoreSubmitInfo values = { VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO, NULL, 1, &value, 0, NULL };
    VkSubmitInfo held_up = { VK_STRUCTURE_TYPE_SUBMIT_INFO, &values, 1, &later, &stage, 0, NULL, 0, NULL };
    VkSemaphoreSignalInfo signal = { VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO, NULL, later, 1 };
    VkResult one = VK_ERROR_UNKNOWN, r2;
    uint32_t i = 0;
    VkPresentInfoKHR present = { VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, NULL, 1, &drawn, 1, &swapchain, &i, &one };

    r2 = vkAcquireNextImageKHR(device, swapchain, UINT64_MAX, taken, VK_NULL_HANDLE, &i);
    if (r2 < 0) return r2;
    vkBeginCommandBuffer(commands, &begin);
    barrier.image = images[i];
    vkCmdPipelineBarrier(commands, stage, stage, 0, 0, NULL, 0, NULL, 1, &barrier);
    vkCmdClearColorImage(commands, images[i], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &colour, 1, &whole);
    barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    barrier.dstAccessMask = 0;
    barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    barrier.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    vkCmdPipelineBarrier(commands, stage, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 1, &barrier);
    if (later) submit.signalSemaphoreCount = 0;
    r2 = vkEndCommandBuffer(commands);
    if (r2 == VK_SUCCESS) r2 = vkQueueSubmit(queue, 1, &submit, done);
    if (r2 != VK_SUCCESS) return r2;
    if (later) {
        /* Drawn already: the picture itself waits for nothing. */
        vkWaitForFences(device, 1, &done, VK_TRUE, UINT64_MAX);
        present.waitSemaphoreCount = 0;
        check("work that waits for the program", vkQueueSubmit(queue, 1, &held_up, VK_NULL_HANDLE) == VK_SUCCESS);
    }
    r2 = vkQueuePresentKHR(queue, &present);
    if (later) vkSignalSemaphore(device, &signal);
    vkWaitForFences(device, 1, &done, VK_TRUE, UINT64_MAX);
    vkResetFences(device, 1, &done);
    return r2 == one ? r2 : VK_ERROR_UNKNOWN;
}

/* All images taken: the next has to wait, or says it would. */
static void check_no_image_left(void)
{
    VkFenceCreateInfo info = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    VkFence fences[3];
    uint32_t i, k, seen = 0;

    for (k = 0; k < 3; k++) {
        vkCreateFence(device, &info, NULL, &fences[k]);
        if (vkAcquireNextImageKHR(device, swapchain, 0, VK_NULL_HANDLE, fences[k], &i) == VK_SUCCESS) seen |= 1u << i;
    }
    check("each image is taken once", seen == 7 && vkWaitForFences(device, 3, fences, VK_TRUE, UINT64_MAX) == VK_SUCCESS);
    check("then there is none ready", vkAcquireNextImageKHR(device, swapchain, 0, VK_NULL_HANDLE, fences[0], &i) == VK_NOT_READY);
    check("nor within a time", vkAcquireNextImageKHR(device, swapchain, 20000000, VK_NULL_HANDLE, fences[0], &i) == VK_TIMEOUT);
    for (k = 0; k < 3; k++) vkDestroyFence(device, fences[k], NULL);
}

/* A frame presented while the queue is held up by work that waits for the
 * same thread's next call. */
static void check_a_late_frame(void)
{
    VkSemaphoreTypeCreateInfo type = { VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, NULL, VK_SEMAPHORE_TYPE_TIMELINE, 0 };
    VkSemaphoreCreateInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &type, 0 };

    if (!timelines) return;
    check("a timeline semaphore", vkCreateSemaphore(device, &info, NULL, &later) == VK_SUCCESS);
    check("a frame presented behind that", draw(1.0f, 0.0f, 1.0f) == VK_SUCCESS);
    vkDeviceWaitIdle(device);
    vkDestroySemaphore(device, later, NULL);
    later = VK_NULL_HANDLE;
}

static void run(void)
{
    VkResult r = VK_SUCCESS;
    ULONG before, after;
    HWND frame = WinQueryWindow(client, QW_PARENT);
    SWP swp;
    int i;

    if (!make_swapchain()) return;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &before, sizeof before);
    for (i = 0; i < FRAMES && r == VK_SUCCESS; i++) {
        float t = (float)i / (FRAMES - 1);
        r = draw(1.0f - t, t * 0.7f, 0.0f);
    }
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &after, sizeof after);
    check("frames presented", r == VK_SUCCESS);
    /* At 240 Hz, the fastest a desktop is taken for, 29 frames take 120 ms. */
    check("in the display's rhythm", after - before >= 100);
    fprintf(stderr, "%d frames in %lu ms\n", FRAMES, (unsigned long)(after - before));

    WinQueryWindowPos(frame, &swp);
    DosSleep(700); /* the picture before, for whoever looks */
    WinSetWindowPos(frame, NULLHANDLE, 0, 0, swp.cx - 100, swp.cy - 60, SWP_SIZE);
    check("a window of another size is told", draw(0.0f, 0.0f, 1.0f) == VK_SUBOPTIMAL_KHR);
    if (!make_swapchain()) return;
    check_a_late_frame();
    check("a frame of the new size", draw(1.0f, 0.5f, 0.0f) == VK_SUCCESS);
    check_no_image_left();
}

static void stop(void)
{
    vkDeviceWaitIdle(device);
    vkDestroySwapchainKHR(device, swapchain, NULL);
    vkDestroyFence(device, done, NULL);
    vkDestroySemaphore(device, taken, NULL);
    /* What is left of the device goes with it. */
    vkDestroyDevice(device, NULL);
    vkDestroySurfaceKHR(instance, surface, NULL);
    vkDestroyInstance(instance, NULL);
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) { /* Vulkan's picture stays. */
        WinEndPaint(WinBeginPaint(hwnd, NULLHANDLE, NULL));
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    HWND frame;
    QMSG qmsg;

    WinRegisterClass(hab, (PSZ)"Vulkan", client_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PSZ)"Vulkan", (PSZ)"Vulkan in a PM window", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, 60, 120, 420, 300, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);
    if (start()) {
        run();
        puts(failures ? "we_vulkan_window: FAILED" : "we_vulkan_window: all checks passed");
        fflush(stdout);
        while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
        stop();
        puts("we_vulkan_window: closed, and Vulkan with it");
    } else if (!failures) {
        puts("skip: no Vulkan driver here");
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return failures != 0;
}
