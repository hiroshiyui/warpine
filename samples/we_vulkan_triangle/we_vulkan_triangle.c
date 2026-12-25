/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_triangle - a triangle that turns in a PM window, drawn by a WE
 * program with Vulkan (ADR-0217): two shaders, a graphics pipeline and a
 * render pass whose pictures are the swapchain's images. It turns once and
 * a little further, says how that went, and stays until its window is
 * closed. `we_vulkan_triangle on` turns until then. Vulkan 1.0 and the
 * swapchain are all it needs. */

#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <wrpvk.h>
#include "shaders.h"

#define FRAMES 90
#define MAX_IMAGES 8
#define TURN 6.2831853f
/* Where it stops. */
#define REST 0.6f

static int failures;
static HWND client;
static VkInstance instance;
static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static VkSurfaceKHR surface;
static VkSwapchainKHR swapchain;
static VkExtent2D extent;
static uint32_t family, count = MAX_IMAGES;
static VkImage images[MAX_IMAGES];
static VkImageView views[MAX_IMAGES];
static VkFramebuffer frames[MAX_IMAGES];
static VkRenderPass pass;
static VkPipelineLayout layout;
static VkPipeline pipeline;
static VkCommandPool pool;
static VkCommandBuffer commands;
static VkSemaphore taken, drawn;
static VkFence done;

static int check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) failures++;
    return ok;
}

/* An instance, the window's surface and a device. 0 when there is no driver. */
static int start(void)
{
    static const char *surface_names[] = { VK_KHR_SURFACE_EXTENSION_NAME, VK_WRP_PM_SURFACE_EXTENSION_NAME };
    static const char *swapchain_names[] = { VK_KHR_SWAPCHAIN_EXTENSION_NAME };
    static const float priority = 1.0f;
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, NULL, 0, NULL, 2, surface_names };
    VkPMSurfaceCreateInfoWRP window = { VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP, NULL, 0, client };
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo of = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 1, swapchain_names, NULL };
    VkQueueFamilyProperties families[16];
    VkBool32 can = VK_FALSE;
    uint32_t n = 1, known = 16;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) return 0;
    check("a surface", vkCreatePMSurfaceWRP(instance, &window, NULL, &surface) == VK_SUCCESS);
    if (!check("a device", vkEnumeratePhysicalDevices(instance, &n, &physical) >= 0 && n == 1)) return 1;
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &known, families);
    for (family = 0; family < known; family++)
        if (families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT
            && vkGetPhysicalDeviceSurfaceSupportKHR(physical, family, surface, &can) == VK_SUCCESS && can) break;
    queues.queueFamilyIndex = family;
    if (check("a queue that draws and presents", family < known && vkCreateDevice(physical, &of, NULL, &device) == VK_SUCCESS))
        vkGetDeviceQueue(device, family, 0, &queue);
    return 1;
}

static int make_frames(void)
{
    VkSwapchainCreateInfoKHR info = { .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR };
    VkAttachmentDescription picture = { 0, VK_FORMAT_B8G8R8A8_UNORM, VK_SAMPLE_COUNT_1_BIT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE,
        VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR };
    VkAttachmentReference colour = { 0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
    VkSubpassDescription subpass = { 0, VK_PIPELINE_BIND_POINT_GRAPHICS, 0, NULL, 1, &colour, NULL, NULL, 0, NULL };
    VkSubpassDependency before = { VK_SUBPASS_EXTERNAL, 0, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, 0, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, 0 };
    VkRenderPassCreateInfo pass_info = { VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, NULL, 0, 1, &picture, 1, &subpass, 1, &before };
    VkSurfaceCapabilitiesKHR can;
    uint32_t i;

    if (!check("the surface's size", vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physical, surface, &can) == VK_SUCCESS)) return 0;
    info.surface = surface;
    info.minImageCount = can.minImageCount;
    info.imageFormat = VK_FORMAT_B8G8R8A8_UNORM;
    info.imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    info.imageExtent = extent = can.currentExtent;
    info.imageArrayLayers = 1;
    info.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    info.preTransform = can.currentTransform;
    info.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    info.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    info.clipped = VK_TRUE;
    if (!check("a swapchain to draw into", vkCreateSwapchainKHR(device, &info, NULL, &swapchain) == VK_SUCCESS
               && vkGetSwapchainImagesKHR(device, swapchain, &count, images) == VK_SUCCESS)) return 0;
    if (!check("a render pass", vkCreateRenderPass(device, &pass_info, NULL, &pass) == VK_SUCCESS)) return 0;
    for (i = 0; i < count; i++) {
        VkImageViewCreateInfo view = { VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, NULL, 0, images[i], VK_IMAGE_VIEW_TYPE_2D, info.imageFormat, { 0, 0, 0, 0 }, { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
        VkFramebufferCreateInfo frame = { VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, NULL, 0, pass, 1, &views[i], extent.width, extent.height, 1 };
        if (vkCreateImageView(device, &view, NULL, &views[i]) != VK_SUCCESS || vkCreateFramebuffer(device, &frame, NULL, &frames[i]) != VK_SUCCESS)
            return check("a framebuffer of each image", 0);
    }
    return check("a framebuffer of each image", 1);
}

static int make_pipeline(void)
{
    VkShaderModuleCreateInfo codes[] = { { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, sizeof turning_vert, turning_vert },
                                         { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, sizeof turning_frag, turning_frag } };
    VkPipelineShaderStageCreateInfo stages[] = {
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_VERTEX_BIT, VK_NULL_HANDLE, "main", NULL },
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_FRAGMENT_BIT, VK_NULL_HANDLE, "main", NULL },
    };
    VkViewport view = { 0, 0, (float)extent.width, (float)extent.height, 0, 1 };
    VkRect2D cut = { { 0, 0 }, extent };
    VkPipelineVertexInputStateCreateInfo vertex = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
    VkPipelineInputAssemblyStateCreateInfo assembly = { VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, NULL, 0, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST, VK_FALSE };
    VkPipelineViewportStateCreateInfo viewport = { VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, NULL, 0, 1, &view, 1, &cut };
    VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .lineWidth = 1 };
    VkPipelineMultisampleStateCreateInfo multi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
    VkPipelineColorBlendAttachmentState attachment = { .colorWriteMask = 0xF };
    VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &attachment };
    VkPushConstantRange range = { VK_SHADER_STAGE_VERTEX_BIT, 0, 8 };
    VkPipelineLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 0, NULL, 1, &range };
    VkGraphicsPipelineCreateInfo info = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .stageCount = 2, .pStages = stages, .pVertexInputState = &vertex,
        .pInputAssemblyState = &assembly, .pViewportState = &viewport, .pRasterizationState = &raster, .pMultisampleState = &multi, .pColorBlendState = &blend, .renderPass = pass };
    int i, ok = 1;

    for (i = 0; i < 2; i++) ok &= vkCreateShaderModule(device, &codes[i], NULL, &stages[i].module) == VK_SUCCESS;
    ok = check("two shaders", ok && vkCreatePipelineLayout(device, &layout_info, NULL, &layout) == VK_SUCCESS);
    info.layout = layout;
    ok = ok && check("a graphics pipeline", vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline) == VK_SUCCESS);
    for (i = 0; i < 2; i++) vkDestroyShaderModule(device, stages[i].module, NULL);
    return ok;
}

static int make_the_rest(void)
{
    VkCommandPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, family };
    VkCommandBufferAllocateInfo buffers = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1 };
    VkSemaphoreCreateInfo semaphore = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, NULL, 0 };
    VkFenceCreateInfo fence = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    return check("what a frame needs", vkCreateCommandPool(device, &pool_info, NULL, &pool) == VK_SUCCESS
                 && (buffers.commandPool = pool, vkAllocateCommandBuffers(device, &buffers, &commands)) == VK_SUCCESS
                 && vkCreateSemaphore(device, &semaphore, NULL, &taken) == VK_SUCCESS && vkCreateSemaphore(device, &semaphore, NULL, &drawn) == VK_SUCCESS
                 && vkCreateFence(device, &fence, NULL, &done) == VK_SUCCESS);
}

static VkResult draw(float angle)
{
    float push[2] = { angle, (float)extent.height / (float)extent.width };
    VkCommandBufferBeginInfo begin = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL };
    VkClearValue night = { .color = { { 0.05f, 0.05f, 0.15f, 1 } } };
    VkRenderPassBeginInfo inside = { VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, NULL, pass, VK_NULL_HANDLE, { { 0, 0 }, extent }, 1, &night };
    VkPipelineStageFlags stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo submit = { VK_STRUCTURE_TYPE_SUBMIT_INFO, NULL, 1, &taken, &stage, 1, &commands, 1, &drawn };
    uint32_t i = 0;
    VkPresentInfoKHR present = { VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, NULL, 1, &drawn, 1, &swapchain, &i, NULL };
    VkResult r = vkAcquireNextImageKHR(device, swapchain, UINT64_MAX, taken, VK_NULL_HANDLE, &i);

    if (r < 0) return r;
    vkBeginCommandBuffer(commands, &begin);
    inside.framebuffer = frames[i];
    vkCmdBeginRenderPass(commands, &inside, VK_SUBPASS_CONTENTS_INLINE);
    vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
    vkCmdPushConstants(commands, layout, VK_SHADER_STAGE_VERTEX_BIT, 0, sizeof push, push);
    vkCmdDraw(commands, 3, 1, 0, 0);
    vkCmdEndRenderPass(commands);
    r = vkEndCommandBuffer(commands);
    if (r == VK_SUCCESS) r = vkQueueSubmit(queue, 1, &submit, done);
    if (r != VK_SUCCESS) return r;
    r = vkQueuePresentKHR(queue, &present);
    vkWaitForFences(device, 1, &done, VK_TRUE, UINT64_MAX);
    vkResetFences(device, 1, &done);
    return r;
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) { /* Vulkan's picture stays. */
        WinEndPaint(WinBeginPaint(hwnd, NULLHANDLE, NULL));
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(int argc, char **argv)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER | FCF_MINBUTTON, before, after;
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    int i, turning = 1, on = argc > 1 && strcmp(argv[1], "on") == 0;
    VkResult r = VK_SUCCESS;
    HWND frame;
    QMSG qmsg;

    WinRegisterClass(hab, (PSZ)"Triangle", client_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PSZ)"Triangle", (PSZ)"A turning triangle (Vulkan)", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, 60, 80, 480, 400, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);
    if (!start()) puts("skip: no Vulkan driver here");
    else if (!failures && make_frames() && make_pipeline() && make_the_rest()) {
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &before, sizeof before);
        for (i = 0; r == VK_SUCCESS && turning && (on || i <= FRAMES); i++) {
            r = draw(on || i < FRAMES ? i * (TURN / FRAMES) : TURN + REST);
            while (WinPeekMsg(hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE)) {
                if (qmsg.msg == WM_QUIT) turning = 0;
                else WinDispatchMsg(hab, &qmsg);
            }
        }
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &after, sizeof after);
        fprintf(stderr, "%d frames in %lu ms\n", i, (unsigned long)(after - before));
        check("every frame drawn and presented", r == VK_SUCCESS);
        puts(failures ? "we_vulkan_triangle: FAILED" : "we_vulkan_triangle: all checks passed");
        fflush(stdout);
        while (turning && WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
        vkDeviceWaitIdle(device);
    }
    /* What is left of the device goes with it. */
    if (device) { vkDestroySwapchainKHR(device, swapchain, NULL); vkDestroyDevice(device, NULL); }
    if (instance) { vkDestroySurfaceKHR(instance, surface, NULL); vkDestroyInstance(instance, NULL); }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return failures != 0;
}
