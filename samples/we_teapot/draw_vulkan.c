/* SPDX-License-Identifier: GPL-3.0-or-later */
/* draw_vulkan.c - the teapot by Vulkan 1.0 and a swapchain: a pipeline with
 * a depth buffer, the mesh in a buffer, the matrices as push constants. */
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <wrpvk.h>
#include "scene.h"
#include "shaders.h"

#define MAX_IMAGES 8
#define COLOUR VK_FORMAT_B8G8R8A8_UNORM
#define DEPTH VK_FORMAT_D16_UNORM

static VkInstance instance;
static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static uint32_t family;
static VkSurfaceKHR surface;
static VkRenderPass pass;
static VkPipelineLayout layout;
static VkPipeline pipeline;
static VkBuffer mesh;
static VkDeviceMemory mesh_memory;
static VkCommandPool pool;
static VkCommandBuffer commands;
static VkSemaphore taken, drawn;
static VkFence done;
/* What the window's size decides. */
static VkSwapchainKHR swapchain;
static VkExtent2D extent;
static uint32_t count;
static VkImageView views[MAX_IMAGES], depth_view;
static VkFramebuffer frames[MAX_IMAGES];
static VkImage depth;
static VkDeviceMemory depth_memory;

/* Memory for what `needs` says, of a kind that has `wanted`. */
static VkResult allocate(const VkMemoryRequirements *needs, VkMemoryPropertyFlags wanted, VkDeviceMemory *memory)
{
    VkPhysicalDeviceMemoryProperties all;
    VkMemoryAllocateInfo info = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, NULL, needs->size, 0 };
    vkGetPhysicalDeviceMemoryProperties(physical, &all);
    for (; info.memoryTypeIndex < all.memoryTypeCount; info.memoryTypeIndex++)
        if (needs->memoryTypeBits >> info.memoryTypeIndex & 1 && (all.memoryTypes[info.memoryTypeIndex].propertyFlags & wanted) == wanted)
            return vkAllocateMemory(device, &info, NULL, memory);
    return VK_ERROR_FEATURE_NOT_PRESENT;
}

static void end_frames(void)
{
    uint32_t i;
    for (i = 0; i < count; i++) {
        vkDestroyFramebuffer(device, frames[i], NULL);
        vkDestroyImageView(device, views[i], NULL);
        frames[i] = VK_NULL_HANDLE;
        views[i] = VK_NULL_HANDLE;
    }
    vkDestroyImageView(device, depth_view, NULL);
    vkDestroyImage(device, depth, NULL);
    vkFreeMemory(device, depth_memory, NULL);
    vkDestroySwapchainKHR(device, swapchain, NULL);
    depth_view = VK_NULL_HANDLE;
    depth = VK_NULL_HANDLE;
    depth_memory = VK_NULL_HANDLE;
    swapchain = VK_NULL_HANDLE;
    count = 0;
}

/* The swapchain of the window's size now, with a depth buffer. */
static VkResult make_frames(void)
{
    VkSwapchainCreateInfoKHR info = { .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = surface, .imageFormat = COLOUR,
        .imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, .imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
        .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = VK_PRESENT_MODE_FIFO_KHR, .clipped = VK_TRUE };
    VkImageCreateInfo image = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D, .format = DEPTH, .mipLevels = 1, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT };
    VkImageViewCreateInfo view = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = DEPTH,
        .subresourceRange = { VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1 } };
    VkFramebufferCreateInfo frame = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, .renderPass = pass, .attachmentCount = 2, .layers = 1 };
    VkImage images[MAX_IMAGES];
    VkSurfaceCapabilitiesKHR can;
    VkMemoryRequirements needs;
    uint32_t i, n = MAX_IMAGES;
    VkResult r = vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physical, surface, &can);

    if (r != VK_SUCCESS) return r;
    info.minImageCount = can.minImageCount;
    info.preTransform = can.currentTransform;
    info.imageExtent = extent = can.currentExtent;
    image.extent = (VkExtent3D){ extent.width, extent.height, 1 };
    frame.width = extent.width;
    frame.height = extent.height;
    if ((r = vkCreateSwapchainKHR(device, &info, NULL, &swapchain)) != VK_SUCCESS || (r = vkGetSwapchainImagesKHR(device, swapchain, &n, images)) != VK_SUCCESS
        || (r = vkCreateImage(device, &image, NULL, &depth)) != VK_SUCCESS) return r;
    vkGetImageMemoryRequirements(device, depth, &needs);
    view.image = depth;
    if ((r = allocate(&needs, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, &depth_memory)) != VK_SUCCESS || (r = vkBindImageMemory(device, depth, depth_memory, 0)) != VK_SUCCESS
        || (r = vkCreateImageView(device, &view, NULL, &depth_view)) != VK_SUCCESS) return r;
    view.format = COLOUR;
    view.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    for (i = 0, count = n; r == VK_SUCCESS && i < n; i++) {
        VkImageView both[2];
        view.image = images[i];
        r = vkCreateImageView(device, &view, NULL, &views[i]);
        both[0] = views[i];
        both[1] = depth_view;
        frame.pAttachments = both;
        if (r == VK_SUCCESS) r = vkCreateFramebuffer(device, &frame, NULL, &frames[i]);
    }
    return r;
}

static VkResult make_pass(void)
{
    VkAttachmentDescription both[] = {
        { 0, COLOUR, VK_SAMPLE_COUNT_1_BIT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE, VK_ATTACHMENT_LOAD_OP_DONT_CARE,
          VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR },
        { 0, DEPTH, VK_SAMPLE_COUNT_1_BIT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_ATTACHMENT_LOAD_OP_DONT_CARE,
          VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL } };
    VkAttachmentReference colour = { 0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL }, near = { 1, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL };
    VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &colour, .pDepthStencilAttachment = &near };
    VkPipelineStageFlags stages = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT;
    VkSubpassDependency before = { VK_SUBPASS_EXTERNAL, 0, stages, stages, VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
        VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT, 0 };
    VkRenderPassCreateInfo info = { VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, NULL, 0, 2, both, 1, &subpass, 1, &before };
    return vkCreateRenderPass(device, &info, NULL, &pass);
}

static VkResult make_pipeline(void)
{
    VkShaderModuleCreateInfo codes[] = { { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, sizeof teapot_vert, teapot_vert },
                                         { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, sizeof teapot_frag, teapot_frag } };
    VkPipelineShaderStageCreateInfo stages[] = {
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_VERTEX_BIT, VK_NULL_HANDLE, "main", NULL },
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_FRAGMENT_BIT, VK_NULL_HANDLE, "main", NULL } };
    VkVertexInputBindingDescription binding = { 0, sizeof(struct vertex), VK_VERTEX_INPUT_RATE_VERTEX };
    VkVertexInputAttributeDescription attributes[] = { { 0, 0, VK_FORMAT_R32G32B32_SFLOAT, offsetof(struct vertex, position) },
                                                       { 1, 0, VK_FORMAT_R32G32B32_SFLOAT, offsetof(struct vertex, normal) } };
    VkPipelineVertexInputStateCreateInfo vertex = { VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO, NULL, 0, 1, &binding, 2, attributes };
    VkPipelineInputAssemblyStateCreateInfo assembly = { VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, NULL, 0, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST, VK_FALSE };
    VkPipelineViewportStateCreateInfo viewport = { VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, NULL, 0, 1, NULL, 1, NULL };
    VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .lineWidth = 1 };
    VkPipelineMultisampleStateCreateInfo multi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
    VkPipelineDepthStencilStateCreateInfo nearer = { .sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO, .depthTestEnable = VK_TRUE, .depthWriteEnable = VK_TRUE, .depthCompareOp = VK_COMPARE_OP_LESS };
    VkPipelineColorBlendAttachmentState attachment = { .colorWriteMask = 0xF };
    VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &attachment };
    /* A window that changes its size keeps the pipeline. */
    VkDynamicState changes[] = { VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
    VkPipelineDynamicStateCreateInfo dynamic = { VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, NULL, 0, 2, changes };
    VkPushConstantRange range = { VK_SHADER_STAGE_VERTEX_BIT, 0, 2 * sizeof(float[16]) };
    VkPipelineLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 0, NULL, 1, &range };
    VkGraphicsPipelineCreateInfo info = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .stageCount = 2, .pStages = stages, .pVertexInputState = &vertex,
        .pInputAssemblyState = &assembly, .pViewportState = &viewport, .pRasterizationState = &raster, .pMultisampleState = &multi, .pDepthStencilState = &nearer,
        .pColorBlendState = &blend, .pDynamicState = &dynamic, .renderPass = pass };
    VkResult r = vkCreatePipelineLayout(device, &layout_info, NULL, &layout);
    int i;

    for (i = 0; r == VK_SUCCESS && i < 2; i++) r = vkCreateShaderModule(device, &codes[i], NULL, &stages[i].module);
    info.layout = layout;
    if (r == VK_SUCCESS) r = vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline);
    for (i = 0; i < 2; i++) vkDestroyShaderModule(device, stages[i].module, NULL);
    return r;
}

/* The vertices and after them the indices, in one buffer. */
static VkResult make_mesh_buffer(void)
{
    VkBufferCreateInfo info = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = sizeof vertices + sizeof indices,
        .usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT };
    VkMemoryRequirements needs;
    void *at;
    VkResult r = vkCreateBuffer(device, &info, NULL, &mesh);

    if (r != VK_SUCCESS) return r;
    vkGetBufferMemoryRequirements(device, mesh, &needs);
    if ((r = allocate(&needs, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, &mesh_memory)) != VK_SUCCESS
        || (r = vkBindBufferMemory(device, mesh, mesh_memory, 0)) != VK_SUCCESS || (r = vkMapMemory(device, mesh_memory, 0, VK_WHOLE_SIZE, 0, &at)) != VK_SUCCESS) return r;
    memcpy(at, vertices, sizeof vertices);
    memcpy((char *)at + sizeof vertices, indices, sizeof indices);
    vkUnmapMemory(device, mesh_memory);
    return VK_SUCCESS;
}

static VkResult make_the_rest(void)
{
    VkCommandPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, family };
    VkCommandBufferAllocateInfo buffers = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1 };
    VkSemaphoreCreateInfo semaphore = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, NULL, 0 };
    VkFenceCreateInfo fence = { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0 };
    VkResult r = vkCreateCommandPool(device, &pool_info, NULL, &pool);
    buffers.commandPool = pool;
    if (r == VK_SUCCESS) r = vkAllocateCommandBuffers(device, &buffers, &commands);
    if (r == VK_SUCCESS) r = vkCreateSemaphore(device, &semaphore, NULL, &taken);
    if (r == VK_SUCCESS) r = vkCreateSemaphore(device, &semaphore, NULL, &drawn);
    if (r == VK_SUCCESS) r = vkCreateFence(device, &fence, NULL, &done);
    return r;
}

static void stop(void)
{
    if (device) {
        vkDeviceWaitIdle(device);
        end_frames();
        vkDestroyFence(device, done, NULL);
        vkDestroySemaphore(device, drawn, NULL);
        vkDestroySemaphore(device, taken, NULL);
        vkDestroyCommandPool(device, pool, NULL);
        vkDestroyBuffer(device, mesh, NULL);
        vkFreeMemory(device, mesh_memory, NULL);
        vkDestroyPipeline(device, pipeline, NULL);
        vkDestroyPipelineLayout(device, layout, NULL);
        vkDestroyRenderPass(device, pass, NULL);
        vkDestroyDevice(device, NULL);
    }
    if (instance) {
        vkDestroySurfaceKHR(instance, surface, NULL);
        vkDestroyInstance(instance, NULL);
    }
    done = VK_NULL_HANDLE;
    drawn = taken = VK_NULL_HANDLE;
    pool = VK_NULL_HANDLE;
    mesh = VK_NULL_HANDLE;
    mesh_memory = VK_NULL_HANDLE;
    pipeline = VK_NULL_HANDLE;
    layout = VK_NULL_HANDLE;
    pass = VK_NULL_HANDLE;
    surface = VK_NULL_HANDLE;
    device = NULL;
    instance = NULL;
}

static int start(HAB hab, HWND window)
{
    static const char *surface_names[] = { VK_KHR_SURFACE_EXTENSION_NAME, VK_WRP_PM_SURFACE_EXTENSION_NAME };
    static const char *swapchain_names[] = { VK_KHR_SWAPCHAIN_EXTENSION_NAME };
    static const float priority = 1.0f;
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, NULL, 0, NULL, 2, surface_names };
    VkPMSurfaceCreateInfoWRP on = { VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP, NULL, 0, window };
    VkDeviceQueueCreateInfo queues = { VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, NULL, 0, 0, 1, &priority };
    VkDeviceCreateInfo of = { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, NULL, 0, 1, &queues, 0, NULL, 1, swapchain_names, NULL };
    VkPhysicalDeviceProperties what;
    VkQueueFamilyProperties families[16];
    uint32_t n = 1, known = 16;
    VkBool32 can = VK_FALSE;

    (void)hab;
    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) { instance = NULL; return 0; }
    if (vkEnumeratePhysicalDevices(instance, &n, &physical) < 0 || n != 1) return 0;
    if (vkCreatePMSurfaceWRP(instance, &on, NULL, &surface) != VK_SUCCESS) return -1;
    vkGetPhysicalDeviceProperties(physical, &what);
    snprintf(driver, sizeof driver, "Vulkan %u.%u on %s", VK_API_VERSION_MAJOR(what.apiVersion), VK_API_VERSION_MINOR(what.apiVersion), what.deviceName);
    vkGetPhysicalDeviceQueueFamilyProperties(physical, &known, families);
    for (family = 0; family < known; family++)
        if (families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT
            && vkGetPhysicalDeviceSurfaceSupportKHR(physical, family, surface, &can) == VK_SUCCESS && can) break;
    queues.queueFamilyIndex = family;
    if (family == known || vkCreateDevice(physical, &of, NULL, &device) != VK_SUCCESS) return -1;
    vkGetDeviceQueue(device, family, 0, &queue);
    return make_pass() == VK_SUCCESS && make_pipeline() == VK_SUCCESS && make_mesh_buffer() == VK_SUCCESS && make_the_rest() == VK_SUCCESS && make_frames() == VK_SUCCESS ? 1 : -1;
}

static VkResult draw_once(const struct view *view)
{
    static const VkClearValue clear[] = { { .color = { { BACKGROUND, 1 } } }, { .depthStencil = { 1, 0 } } };
    static const VkDeviceSize none = 0;
    VkCommandBufferBeginInfo begin = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL };
    VkRenderPassBeginInfo inside = { VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, NULL, pass, VK_NULL_HANDLE, { { 0, 0 }, extent }, 2, clear };
    VkPipelineStageFlags stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo submit = { VK_STRUCTURE_TYPE_SUBMIT_INFO, NULL, 1, &taken, &stage, 1, &commands, 1, &drawn };
    VkViewport area = { 0, 0, (float)extent.width, (float)extent.height, 0, 1 };
    VkRect2D cut = { { 0, 0 }, extent };
    uint32_t i = 0;
    VkPresentInfoKHR present = { VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, NULL, 1, &drawn, 1, &swapchain, &i, NULL };
    VkResult r = vkAcquireNextImageKHR(device, swapchain, UINT64_MAX, taken, VK_NULL_HANDLE, &i);

    if (r < 0) return r;
    vkBeginCommandBuffer(commands, &begin);
    inside.framebuffer = frames[i];
    vkCmdBeginRenderPass(commands, &inside, VK_SUBPASS_CONTENTS_INLINE);
    vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
    vkCmdSetViewport(commands, 0, 1, &area);
    vkCmdSetScissor(commands, 0, 1, &cut);
    vkCmdBindVertexBuffers(commands, 0, 1, &mesh, &none);
    vkCmdBindIndexBuffer(commands, mesh, sizeof vertices, VK_INDEX_TYPE_UINT16);
    /* (The two matrices stand side by side in a view.) */
    vkCmdPushConstants(commands, layout, VK_SHADER_STAGE_VERTEX_BIT, 0, 2 * sizeof(float[16]), view);
    vkCmdDrawIndexed(commands, INDICES, 1, 0, 0, 0);
    vkCmdEndRenderPass(commands);
    if ((r = vkEndCommandBuffer(commands)) != VK_SUCCESS || (r = vkQueueSubmit(queue, 1, &submit, done)) != VK_SUCCESS) return r;
    r = vkQueuePresentKHR(queue, &present);
    vkWaitForFences(device, 1, &done, VK_TRUE, UINT64_MAX);
    vkResetFences(device, 1, &done);
    return r;
}

static int draw(const struct view *view)
{
    VkResult r = draw_once(view);
    if (r == VK_SUBOPTIMAL_KHR || r == VK_ERROR_OUT_OF_DATE_KHR) { /* The window has another size. */
        vkDeviceWaitIdle(device);
        end_frames();
        r = make_frames();
        if (r == VK_SUCCESS) r = draw_once(view);
    }
    return r == VK_SUCCESS || r == VK_SUBOPTIMAL_KHR;
}

const struct renderer vulkan = { "Vulkan", start, draw, stop };
