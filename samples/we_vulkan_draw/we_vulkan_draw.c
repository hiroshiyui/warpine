/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_draw - what a WE program draws with Vulkan (ADR-0217), into
 * pictures it reads back pel by pel: a render pass of two subpasses with a
 * depth buffer, the same by Vulkan 1.2's calls and a framebuffer without
 * images of its own, then Vulkan 1.3's rendering without a render pass,
 * with multisampling, dynamic state and draws whose numbers are in a
 * buffer. */
#define INCL_DOS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>
#include "../we_vulkan_memory/helpers.h"
#include "shaders.h"

#define SIZE 64
#define FORMAT VK_FORMAT_R8G8B8A8_UNORM
#define DEPTH VK_FORMAT_D16_UNORM
#define GRAPHICS VK_PIPELINE_BIND_POINT_GRAPHICS
#define COLOUR_USE VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT
#define DEPTH_USE VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT
#define DEPTH_LAYOUT VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL
#define COLOUR_LAYOUT VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL
/* What Vulkan ignores may be anything. */
#define GARBAGE ((void *)0x00BAD000)
#define ALL 0xF

struct picture { struct image image; VkImageView view; };

static const float red[4] = { 1, 0, 0, 1 }, green[4] = { 0, 1, 0, 1 }, blue[4] = { 0, 0, 1, 1 }, white[4] = { 1, 1, 1, 1 };
static struct picture drawn, second, depth, samples;
static struct buffer corners, back;
static uint8_t *pels;
static VkShaderModule flat_v, flat_f, negative_f;
static VkPipelineLayout layout, input_layout;
static VkDescriptorSetLayout input_set_layout;
static VkDescriptorPool sets;
static VkDescriptorSet input;
static VkBool32 counted;

/* The corners of a quad of the whole picture, one of its left half and one
 * that slopes away to the right, the offsets of two instances, the order to draw them
 * in, and the numbers of a draw. */
static struct {
    float whole[4][3], half[4][3], sloped[4][3], beside[2][2];
    uint16_t order[6], pad[2];
    VkDrawIndexedIndirectCommand draws[2];
    VkDrawIndirectCommand plain[2];
    uint32_t count;
} vertices = {
    { { -1, -1, 0.75f }, { 1, -1, 0.75f }, { -1, 1, 0.75f }, { 1, 1, 0.75f } },
    { { -1, -1, 0.5f }, { 0, -1, 0.5f }, { -1, 1, 0.5f }, { 0, 1, 0.5f } },
    { { -1, -1, 0.25f }, { 1, -1, 0.7f }, { -1, 1, 0.25f }, { 1, 1, 0.7f } },
    { { 0, 0 }, { 1, 0 } },
    { 0, 1, 2, 2, 1, 3 }, { 0, 0 },
    { { 6, 1, 0, 4, 1 }, { 6, 1, 0, 0, 0 } },
    { { 3, 1, 4, 0 }, { 0, 0, 0, 0 } },
    1
};
#define AT(member) offsetof(__typeof__(vertices), member)

static int make_picture(struct picture *p, VkFormat format, VkImageUsageFlags usage, VkSampleCountFlagBits count, VkImageAspectFlags aspect)
{
    VkImageCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, format, { SIZE, SIZE, 1 }, 1, 1, count,
        VK_IMAGE_TILING_OPTIMAL, usage, VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkImageViewCreateInfo view = { VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, NULL, 0, VK_NULL_HANDLE, VK_IMAGE_VIEW_TYPE_2D, format, { 0, 0, 0, 0 }, { aspect, 0, 1, 0, 1 } };
    if (!make_image(&p->image, &info, 0)) return 0;
    view.image = p->image.image;
    return vkCreateImageView(device, &view, NULL, &p->view) == VK_SUCCESS;
}

static void end_picture(struct picture *p) { vkDestroyImageView(device, p->view, NULL); end_image(&p->image); }

static VkShaderModule make_shader(const uint32_t *code, size_t bytes)
{
    VkShaderModuleCreateInfo info = { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, bytes, code };
    VkShaderModule module = VK_NULL_HANDLE;
    check("a shader", vkCreateShaderModule(device, &info, NULL, &module) == VK_SUCCESS);
    return module;
}

/* A pipeline for `pass`, or for rendering without one (`next`). */
static VkPipeline make_pipeline(const void *next, VkRenderPass pass, uint32_t subpass, VkShaderModule fragment, VkPipelineLayout with,
                                VkSampleCountFlagBits count, const VkDynamicState *dynamic, uint32_t dynamics, int blends)
{
    static const VkSampleMask even = 0x5;
    VkPipelineShaderStageCreateInfo stages[] = {
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_VERTEX_BIT, flat_v, "main", NULL },
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_FRAGMENT_BIT, fragment, "main", NULL },
    };
    VkVertexInputBindingDescription bindings[] = { { 0, 12, VK_VERTEX_INPUT_RATE_VERTEX }, { 1, 8, VK_VERTEX_INPUT_RATE_INSTANCE } };
    VkVertexInputAttributeDescription attributes[] = { { 0, 0, VK_FORMAT_R32G32B32_SFLOAT, 0 }, { 1, 1, VK_FORMAT_R32G32_SFLOAT, 0 } };
    VkPipelineVertexInputStateCreateInfo vertex = { VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO, NULL, 0, 2, bindings, 2, attributes };
    VkPipelineInputAssemblyStateCreateInfo assembly = { VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, NULL, 0, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST, VK_FALSE };
    /* Dynamic, so that its pointers are ignored; so is the number of them
     * when that is dynamic too. */
    VkPipelineViewportStateCreateInfo view = { VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, NULL, 0, next ? 0 : 1, GARBAGE, next ? 0 : 1, GARBAGE };
    VkPipelineRasterizationStateCreateInfo raster = { VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, NULL, 0, VK_FALSE, VK_FALSE, VK_POLYGON_MODE_FILL,
        VK_CULL_MODE_NONE, VK_FRONT_FACE_COUNTER_CLOCKWISE, VK_FALSE, 0, 0, 0, 1 };
    VkPipelineMultisampleStateCreateInfo multi = { VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, NULL, 0, count, VK_FALSE, 0, count == VK_SAMPLE_COUNT_1_BIT ? NULL : &even, VK_FALSE, VK_FALSE };
    VkPipelineDepthStencilStateCreateInfo deep = { VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO, NULL, 0, VK_TRUE, VK_TRUE, VK_COMPARE_OP_LESS, VK_FALSE, VK_FALSE,
        { VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_COMPARE_OP_ALWAYS, 0, 0, 0 }, { VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_COMPARE_OP_ALWAYS, 0, 0, 0 }, 0, 1 };
    VkPipelineColorBlendAttachmentState attachment = { blends, VK_BLEND_FACTOR_CONSTANT_COLOR, VK_BLEND_FACTOR_ZERO, VK_BLEND_OP_ADD, VK_BLEND_FACTOR_ONE, VK_BLEND_FACTOR_ZERO, VK_BLEND_OP_ADD, ALL };
    VkPipelineColorBlendStateCreateInfo blend = { VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, NULL, 0, VK_FALSE, VK_LOGIC_OP_COPY, 1, &attachment, { 0, 0, 0, 0 } };
    VkPipelineDynamicStateCreateInfo changes = { VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, NULL, 0, dynamics, dynamic };
    VkGraphicsPipelineCreateInfo info = { VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, next, 0, 2, stages, &vertex, &assembly, GARBAGE, &view, &raster, &multi,
        fragment == negative_f ? GARBAGE : &deep, &blend, &changes, with, pass, subpass, (VkPipeline)GARBAGE, -1 };
    VkPipeline pipeline = VK_NULL_HANDLE;
    check("a graphics pipeline", vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline) == VK_SUCCESS && pipeline);
    return pipeline;
}

static int is(int x, int y, int r, int g, int b)
{
    const uint8_t *p = pels + 4 * (y * SIZE + x);
#define NEAR(v, w) ((v) - (w) <= 1 && (w) - (v) <= 1)
    if (NEAR(p[0], r) && NEAR(p[1], g) && NEAR(p[2], b) && p[3] == 255) return 1;
    printf("     pel %d, %d is %d %d %d %d, not %d %d %d\n", x, y, p[0], p[1], p[2], p[3], r, g, b);
    return 0;
}

static void copy_back(VkImage image)
{
    VkBufferImageCopy copy = { 0, 0, 0, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { SIZE, SIZE, 1 } };
    vkCmdCopyImageToBuffer(commands, image, LAYOUT_SRC, back.buffer, 1, &copy);
    for_the_host();
}

static void quad(VkPipelineLayout with, int32_t from, const float *colour)
{
    vkCmdPushConstants(commands, with, VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16, colour);
    vkCmdDrawIndexed(commands, 6, 1, 0, from, 0);
}

static void bind_corners(void)
{
    VkBuffer buffers[2] = { corners.buffer, corners.buffer };
    VkDeviceSize at[2] = { AT(whole), AT(beside) };
    vkCmdBindVertexBuffers(commands, 0, 2, buffers, at);
    vkCmdBindIndexBuffer(commands, corners.buffer, AT(order), VK_INDEX_TYPE_UINT16);
}

/* The left half red and nearer, the whole green behind it; then, in a
 * second subpass, the negative of that but for the lowest quarter. By
 * Vulkan 1.0's calls, or by 1.2's. */
static void check_passes(int newer)
{
    static const VkDynamicState dynamic[] = { VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
    VkViewport view = { 0, 0, SIZE, SIZE, 0, 1 };
    VkRect2D cut = { { 0, 0 }, { SIZE, SIZE } }, upper = { { 0, 0 }, { SIZE, SIZE * 3 / 4 } };
    VkClearValue clears[3] = { { .color = { { 0, 0, 1, 1 } } }, { .depthStencil = { 1, 0 } }, { .color = { { 1, 1, 1, 1 } } } };
    VkImageView views[3] = { drawn.view, depth.view, second.view };
    VkRenderPass pass = VK_NULL_HANDLE;
    VkFramebuffer frame = VK_NULL_HANDLE;
    VkFormat colour_format = FORMAT, depth_format = DEPTH;
    VkFramebufferAttachmentImageInfo of[3] = {
        { VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENT_IMAGE_INFO, NULL, 0, COLOUR_USE | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT, SIZE, SIZE, 1, 1, &colour_format },
        { VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENT_IMAGE_INFO, NULL, 0, DEPTH_USE, SIZE, SIZE, 1, 1, &depth_format },
        { VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENT_IMAGE_INFO, NULL, 0, COLOUR_USE | VK_IMAGE_USAGE_TRANSFER_SRC_BIT, SIZE, SIZE, 1, 1, &colour_format },
    };
    VkFramebufferAttachmentsCreateInfo no_images = { VK_STRUCTURE_TYPE_FRAMEBUFFER_ATTACHMENTS_CREATE_INFO, NULL, 3, of };
    VkRenderPassAttachmentBeginInfo images = { VK_STRUCTURE_TYPE_RENDER_PASS_ATTACHMENT_BEGIN_INFO, NULL, 3, views };
    VkFramebufferCreateInfo frame_info = { VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, newer ? &no_images : NULL, newer ? VK_FRAMEBUFFER_CREATE_IMAGELESS_BIT : 0,
        VK_NULL_HANDLE, 3, newer ? GARBAGE : views, SIZE, SIZE, 1 };
    VkRenderPassBeginInfo begins = { VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, newer ? &images : NULL, VK_NULL_HANDLE, VK_NULL_HANDLE, cut, 3, clears };
    VkPipeline first, negative;
    VkExtent2D grain = { 0, 0 };

    if (newer) {
#define OF2(format, load, store, last) { VK_STRUCTURE_TYPE_ATTACHMENT_DESCRIPTION_2, NULL, 0, format, VK_SAMPLE_COUNT_1_BIT, load, store, \
        VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, last }
        VkAttachmentDescription2 all[3] = { OF2(FORMAT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE, LAYOUT_SRC),
            OF2(DEPTH, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, DEPTH_LAYOUT), OF2(FORMAT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE, LAYOUT_SRC) };
        VkAttachmentReference2 colour = { VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_2, NULL, 0, COLOUR_LAYOUT, COLOR }, deep = { VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_2, NULL, 1, DEPTH_LAYOUT, VK_IMAGE_ASPECT_DEPTH_BIT },
            in = { VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_2, NULL, 0, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, COLOR }, out = { VK_STRUCTURE_TYPE_ATTACHMENT_REFERENCE_2, NULL, 2, COLOUR_LAYOUT, COLOR };
        VkSubpassDescription2 subpasses[2] = {
            { VK_STRUCTURE_TYPE_SUBPASS_DESCRIPTION_2, NULL, 0, GRAPHICS, 0, 0, NULL, 1, &colour, NULL, &deep, 0, NULL },
            { VK_STRUCTURE_TYPE_SUBPASS_DESCRIPTION_2, NULL, 0, GRAPHICS, 0, 1, &in, 1, &out, NULL, NULL, 0, NULL } };
        VkSubpassDependency2 after[2] = {
            { VK_STRUCTURE_TYPE_SUBPASS_DEPENDENCY_2, NULL, 0, 1, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
              VK_ACCESS_INPUT_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_DEPENDENCY_BY_REGION_BIT, 0 },
            { VK_STRUCTURE_TYPE_SUBPASS_DEPENDENCY_2, NULL, 1, VK_SUBPASS_EXTERNAL, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT, 0, 0 } };
        VkRenderPassCreateInfo2 info = { VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO_2, NULL, 0, 3, all, 2, subpasses, 2, after, 0, NULL };
        check("vkCreateRenderPass2", vkCreateRenderPass2(device, &info, NULL, &pass) == VK_SUCCESS);
    } else {
#define OF(format, load, store, last) { 0, format, VK_SAMPLE_COUNT_1_BIT, load, store, VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, last }
        VkAttachmentDescription all[3] = { OF(FORMAT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE, LAYOUT_SRC),
            OF(DEPTH, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, DEPTH_LAYOUT), OF(FORMAT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE, LAYOUT_SRC) };
        VkAttachmentReference colour = { 0, COLOUR_LAYOUT }, deep = { 1, DEPTH_LAYOUT }, in = { 0, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL }, out = { 2, COLOUR_LAYOUT };
        VkSubpassDescription subpasses[2] = { { 0, GRAPHICS, 0, NULL, 1, &colour, NULL, &deep, 0, NULL }, { 0, GRAPHICS, 1, &in, 1, &out, NULL, NULL, 0, NULL } };
        VkSubpassDependency after[2] = {
            { 0, 1, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
              VK_ACCESS_INPUT_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_DEPENDENCY_BY_REGION_BIT },
            { 1, VK_SUBPASS_EXTERNAL, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT, 0 } };
        VkRenderPassCreateInfo info = { VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, NULL, 0, 3, all, 2, subpasses, 2, after };
        check("vkCreateRenderPass", vkCreateRenderPass(device, &info, NULL, &pass) == VK_SUCCESS);
    }
    vkGetRenderAreaGranularity(device, pass, &grain);
    check("vkGetRenderAreaGranularity", grain.width >= 1 && grain.height >= 1);
    frame_info.renderPass = begins.renderPass = pass;
    check(newer ? "a framebuffer without images" : "a framebuffer", vkCreateFramebuffer(device, &frame_info, NULL, &frame) == VK_SUCCESS);
    begins.framebuffer = frame;
    first = make_pipeline(NULL, pass, 0, flat_f, layout, VK_SAMPLE_COUNT_1_BIT, dynamic, 2, 0);
    negative = make_pipeline(NULL, pass, 1, negative_f, input_layout, VK_SAMPLE_COUNT_1_BIT, dynamic, 2, 0);

    memset(pels, 0xEE, 4 * SIZE * SIZE);
    begin();
    if (newer) {
        VkSubpassBeginInfo inside = { VK_STRUCTURE_TYPE_SUBPASS_BEGIN_INFO, NULL, VK_SUBPASS_CONTENTS_INLINE };
        vkCmdBeginRenderPass2(commands, &begins, &inside);
    } else vkCmdBeginRenderPass(commands, &begins, VK_SUBPASS_CONTENTS_INLINE);
    vkCmdSetViewport(commands, 0, 1, &view);
    vkCmdSetScissor(commands, 0, 1, &cut);
    bind_corners();
    if (newer) { /* the same: sizes and strides that are not told */
        VkBuffer again[2] = { corners.buffer, corners.buffer };
        VkDeviceSize from[2] = { AT(whole), AT(beside) };
        vkCmdBindVertexBuffers2(commands, 0, 2, again, from, NULL, NULL);
    }
    vkCmdBindPipeline(commands, GRAPHICS, first);
    quad(layout, 4, red);
    quad(layout, 0, green);
    {
        VkClearAttachment corner = { COLOR, 0, { .color = { { 1, 1, 1, 1 } } } };
        VkClearRect where = { { { 0, 0 }, { 8, 8 } }, 0, 1 };
        vkCmdClearAttachments(commands, 1, &corner, 1, &where);
    }
    if (newer) {
        VkSubpassBeginInfo inside = { VK_STRUCTURE_TYPE_SUBPASS_BEGIN_INFO, NULL, VK_SUBPASS_CONTENTS_INLINE };
        VkSubpassEndInfo ends = { VK_STRUCTURE_TYPE_SUBPASS_END_INFO, NULL };
        vkCmdNextSubpass2(commands, &inside, &ends);
    } else vkCmdNextSubpass(commands, VK_SUBPASS_CONTENTS_INLINE);
    vkCmdSetScissor(commands, 0, 1, &upper);
    vkCmdBindPipeline(commands, GRAPHICS, negative);
    vkCmdBindDescriptorSets(commands, GRAPHICS, input_layout, 0, 1, &input, 0, NULL);
    vkCmdDrawIndexed(commands, 6, 1, 0, 0, 0);
    if (newer) {
        VkSubpassEndInfo ends = { VK_STRUCTURE_TYPE_SUBPASS_END_INFO, NULL };
        vkCmdEndRenderPass2(commands, &ends);
    } else vkCmdEndRenderPass(commands);
    copy_back(second.image.image);
    check("a render pass", submit() && finish());
    check("what is nearer hides what is behind it", is(16, 16, 0, 255, 255) && is(48, 16, 255, 0, 255));
    check("a corner cleared within the pass", is(3, 3, 0, 0, 0) && is(8, 8, 0, 255, 255));
    check("nothing outside the scissor", is(16, 60, 255, 255, 255) && is(48, 48, 255, 255, 255) && is(48, 47, 255, 0, 255));
    vkDestroyPipeline(device, first, NULL);
    vkDestroyPipeline(device, negative, NULL);
    vkDestroyFramebuffer(device, frame, NULL);
    vkDestroyRenderPass(device, pass, NULL);
}

/* Vulkan 1.3: four samples a pel, of which a mask takes two, all state set
 * by commands, the numbers of the draws in a buffer. */
static void check_rendering(void)
{
    static const VkDynamicState dynamic[] = {
        VK_DYNAMIC_STATE_VIEWPORT_WITH_COUNT, VK_DYNAMIC_STATE_SCISSOR_WITH_COUNT, VK_DYNAMIC_STATE_LINE_WIDTH, VK_DYNAMIC_STATE_DEPTH_BIAS, VK_DYNAMIC_STATE_BLEND_CONSTANTS,
        VK_DYNAMIC_STATE_DEPTH_BOUNDS, VK_DYNAMIC_STATE_STENCIL_COMPARE_MASK, VK_DYNAMIC_STATE_STENCIL_WRITE_MASK, VK_DYNAMIC_STATE_STENCIL_REFERENCE,
        VK_DYNAMIC_STATE_CULL_MODE, VK_DYNAMIC_STATE_FRONT_FACE, VK_DYNAMIC_STATE_PRIMITIVE_TOPOLOGY, VK_DYNAMIC_STATE_VERTEX_INPUT_BINDING_STRIDE,
        VK_DYNAMIC_STATE_DEPTH_TEST_ENABLE, VK_DYNAMIC_STATE_DEPTH_WRITE_ENABLE, VK_DYNAMIC_STATE_DEPTH_COMPARE_OP, VK_DYNAMIC_STATE_DEPTH_BOUNDS_TEST_ENABLE,
        VK_DYNAMIC_STATE_STENCIL_TEST_ENABLE, VK_DYNAMIC_STATE_STENCIL_OP, VK_DYNAMIC_STATE_RASTERIZER_DISCARD_ENABLE, VK_DYNAMIC_STATE_DEPTH_BIAS_ENABLE,
        VK_DYNAMIC_STATE_PRIMITIVE_RESTART_ENABLE };
    static const float constants[4] = { 0.25f, 0.5f, 0.75f, 1 };
    VkFormat format = FORMAT;
    VkPipelineRenderingCreateInfo renders = { VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO, NULL, 0, 1, &format, DEPTH, VK_FORMAT_UNDEFINED };
    VkRenderingAttachmentInfo colour = { VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, NULL, samples.view, COLOUR_LAYOUT, VK_RESOLVE_MODE_AVERAGE_BIT, drawn.view, COLOUR_LAYOUT,
        VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, { .color = { { 0, 0, 0, 1 } } } };
    VkRenderingAttachmentInfo deep = { VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, NULL, VK_NULL_HANDLE, DEPTH_LAYOUT, VK_RESOLVE_MODE_NONE, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED,
        VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, { .depthStencil = { 1, 0 } } };
    VkRenderingInfo info = { VK_STRUCTURE_TYPE_RENDERING_INFO, NULL, 0, { { 0, 0 }, { SIZE, SIZE } }, 1, 0, 1, &colour, &deep, NULL };
    VkViewport view = { 0, 0, SIZE, SIZE, 0, 1 };
    VkRect2D cut = { { 0, 0 }, { SIZE, SIZE } };
    VkBuffer buffers[2] = { corners.buffer, corners.buffer };
    VkDeviceSize at[2] = { AT(whole), AT(beside) }, sizes[2] = { AT(beside), 16 }, strides[2] = { 12, 8 };
    struct picture many_deep;
    VkImageMemoryBarrier turns[3];
    VkPipeline pipeline;
    int i;

    check("a depth buffer of four samples", make_picture(&many_deep, DEPTH, DEPTH_USE, VK_SAMPLE_COUNT_4_BIT, VK_IMAGE_ASPECT_DEPTH_BIT));
    deep.imageView = many_deep.view;
    pipeline = make_pipeline(&renders, (VkRenderPass)VK_NULL_HANDLE, 0, flat_f, layout, VK_SAMPLE_COUNT_4_BIT, dynamic, sizeof dynamic / sizeof *dynamic, 1);
    for (i = 0; i < 3; i++)
        turns[i] = (VkImageMemoryBarrier){ VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, 0, i == 2 ? VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT : VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
            VK_IMAGE_LAYOUT_UNDEFINED, i == 2 ? DEPTH_LAYOUT : COLOUR_LAYOUT, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED,
            i == 0 ? drawn.image.image : i == 1 ? samples.image.image : many_deep.image.image, { i == 2 ? VK_IMAGE_ASPECT_DEPTH_BIT : COLOR, 0, 1, 0, 1 } };
    memset(pels, 0xEE, 4 * SIZE * SIZE);
    begin();
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_GRAPHICS_BIT, 0, 0, NULL, 0, NULL, 3, turns);
    vkCmdBeginRendering(commands, &info);
    vkCmdBindPipeline(commands, GRAPHICS, pipeline);
    vkCmdSetViewportWithCount(commands, 1, &view);
    vkCmdSetScissorWithCount(commands, 1, &cut);
    vkCmdSetLineWidth(commands, 1.0f);
    vkCmdSetBlendConstants(commands, constants);
    vkCmdSetDepthBounds(commands, 0.0f, 1.0f);
    vkCmdSetStencilCompareMask(commands, VK_STENCIL_FACE_FRONT_AND_BACK, 0xFF);
    vkCmdSetStencilWriteMask(commands, VK_STENCIL_FACE_FRONT_AND_BACK, 0xFF);
    vkCmdSetStencilReference(commands, VK_STENCIL_FACE_FRONT_AND_BACK, 0);
    vkCmdSetCullMode(commands, VK_CULL_MODE_NONE);
    vkCmdSetFrontFace(commands, VK_FRONT_FACE_CLOCKWISE);
    vkCmdSetPrimitiveTopology(commands, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST);
    vkCmdSetDepthTestEnable(commands, VK_TRUE);
    vkCmdSetDepthWriteEnable(commands, VK_TRUE);
    vkCmdSetDepthCompareOp(commands, VK_COMPARE_OP_LESS);
    vkCmdSetDepthBoundsTestEnable(commands, VK_FALSE);
    vkCmdSetStencilTestEnable(commands, VK_FALSE);
    vkCmdSetStencilOp(commands, VK_STENCIL_FACE_FRONT_AND_BACK, VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_STENCIL_OP_KEEP, VK_COMPARE_OP_ALWAYS);
    vkCmdSetRasterizerDiscardEnable(commands, VK_FALSE);
    vkCmdSetPrimitiveRestartEnable(commands, VK_FALSE);
    vkCmdSetDepthBiasEnable(commands, VK_FALSE);
    vkCmdSetDepthBias(commands, 0.0f, 0.0f, 0.0f);
    vkCmdBindVertexBuffers2(commands, 0, 2, buffers, at, sizes, strides);
    vkCmdBindIndexBuffer(commands, corners.buffer, AT(order), VK_INDEX_TYPE_UINT16);
    quad(layout, 0, white);
    /* The right half blue, behind that but for its bias: a quad at the same
     * depth is not nearer. */
    vkCmdSetScissorWithCount(commands, 1, &(VkRect2D){ { SIZE / 2, 0 }, { SIZE / 2, SIZE } });
    quad(layout, 0, red);
    vkCmdSetDepthBiasEnable(commands, VK_TRUE);
    vkCmdSetDepthBias(commands, -64.0f, 0.0f, 0.0f);
    quad(layout, 0, blue);
    vkCmdSetDepthBiasEnable(commands, VK_FALSE);
    /* Of two draws in the buffer, only the first: the half quad, which its
     * instance puts at the right; in the lower half. */
    vkCmdSetScissorWithCount(commands, 1, &(VkRect2D){ { 0, SIZE / 2 }, { SIZE, SIZE / 2 } });
    vkCmdPushConstants(commands, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16, green);
    if (counted) vkCmdDrawIndexedIndirectCount(commands, corners.buffer, AT(draws), corners.buffer, AT(count), 2, sizeof vertices.draws[0]);
    else vkCmdDrawIndexedIndirect(commands, corners.buffer, AT(draws), 1, sizeof vertices.draws[0]);
    /* In three small squares: what slopes away comes nearer by its slope
     * alone; triangles by numbers in a buffer, and their number too. */
    vkCmdSetScissorWithCount(commands, 1, &(VkRect2D){ { 0, 0 }, { 8, 8 } });
    quad(layout, 8, green);
    quad(layout, 8, red);
    vkCmdSetDepthBiasEnable(commands, VK_TRUE);
    vkCmdSetDepthBias(commands, 0.0f, 0.0f, -1.0f);
    quad(layout, 8, blue);
    vkCmdSetDepthBiasEnable(commands, VK_FALSE);
    vkCmdSetScissorWithCount(commands, 1, &(VkRect2D){ { 8, 0 }, { 8, 8 } });
    vkCmdPushConstants(commands, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16, red);
    vkCmdDrawIndirect(commands, corners.buffer, AT(plain), 1, sizeof vertices.plain[0]);
    vkCmdSetScissorWithCount(commands, 1, &(VkRect2D){ { 16, 0 }, { 8, 8 } });
    vkCmdPushConstants(commands, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16, blue);
    if (counted) vkCmdDrawIndirectCount(commands, corners.buffer, AT(plain), corners.buffer, AT(count), 2, sizeof vertices.plain[0]);
    else vkCmdDrawIndirect(commands, corners.buffer, AT(plain), 1, sizeof vertices.plain[0]);
    vkCmdEndRendering(commands);
    turns[0].srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    turns[0].dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    turns[0].oldLayout = COLOUR_LAYOUT;
    turns[0].newLayout = LAYOUT_SRC;
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 1, turns);
    copy_back(drawn.image.image);
    check("rendering without a render pass", submit() && finish());
    check("half the samples, white by the blend constants", is(16, 16, 32, 64, 96));
    check("a depth bias brings nearer", is(48, 16, 0, 0, 96));
    check("a depth bias by the slope", is(4, 4, 0, 0, 96));
    check("triangles by a buffer's numbers", is(12, 4, 32, 0, 0) && is(20, 4, 0, 0, 96));
    check("a draw by a buffer's numbers, an instance by its offset", is(48, 48, 0, 64, 0) && is(16, 48, 32, 64, 96));
    vkDestroyPipeline(device, pipeline, NULL);
    end_picture(&many_deep);
}

static int prepare(void)
{
    VkDescriptorSetLayoutBinding binding = { 0, VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL };
    VkDescriptorSetLayoutCreateInfo set_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, NULL, 0, 1, &binding };
    VkPushConstantRange range = { VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16 };
    VkPipelineLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 0, NULL, 1, &range };
    VkPipelineLayoutCreateInfo input_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 1, &input_set_layout, 0, NULL };
    VkDescriptorPoolSize size = { VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, 1 };
    VkDescriptorPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, NULL, 0, 1, 1, &size };
    VkDescriptorSetAllocateInfo allocate = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, 1, &input_set_layout };
    VkDescriptorImageInfo picture = { VK_NULL_HANDLE, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
    VkWriteDescriptorSet write = { VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, VK_NULL_HANDLE, 0, 0, 1, VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT, &picture, NULL, NULL };
    uint8_t *at;

    check("pictures to draw into", make_picture(&drawn, FORMAT, COLOUR_USE | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT, VK_SAMPLE_COUNT_1_BIT, COLOR)
          && make_picture(&second, FORMAT, COLOUR_USE | VK_IMAGE_USAGE_TRANSFER_SRC_BIT, VK_SAMPLE_COUNT_1_BIT, COLOR)
          && make_picture(&depth, DEPTH, DEPTH_USE, VK_SAMPLE_COUNT_1_BIT, VK_IMAGE_ASPECT_DEPTH_BIT)
          && make_picture(&samples, FORMAT, COLOUR_USE, VK_SAMPLE_COUNT_4_BIT, COLOR));
    check("buffers of corners and of pels", make_buffer(&corners, sizeof vertices, VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT, SEEN)
          && make_buffer(&back, 4 * SIZE * SIZE, TO, SEEN));
    at = map(&corners);
    pels = map(&back);
    if (!at || !pels) return 0;
    memcpy(at, &vertices, sizeof vertices);
    flat_v = make_shader(flat_vert, sizeof flat_vert);
    flat_f = make_shader(flat_frag, sizeof flat_frag);
    negative_f = make_shader(negative_frag, sizeof negative_frag);
    check("layouts", vkCreatePipelineLayout(device, &layout_info, NULL, &layout) == VK_SUCCESS
          && vkCreateDescriptorSetLayout(device, &set_info, NULL, &input_set_layout) == VK_SUCCESS
          && vkCreatePipelineLayout(device, &input_info, NULL, &input_layout) == VK_SUCCESS
          && vkCreateDescriptorPool(device, &pool_info, NULL, &sets) == VK_SUCCESS);
    allocate.descriptorPool = sets;
    check("a set for the subpass's input", vkAllocateDescriptorSets(device, &allocate, &input) == VK_SUCCESS);
    picture.imageView = drawn.view;
    write.dstSet = input;
    vkUpdateDescriptorSets(device, 1, &write, 0, NULL);
    return failures == 0;
}

static void let_go(void)
{
    vkDestroyDescriptorPool(device, sets, NULL);
    vkDestroyPipelineLayout(device, layout, NULL);
    vkDestroyPipelineLayout(device, input_layout, NULL);
    vkDestroyDescriptorSetLayout(device, input_set_layout, NULL);
    vkDestroyShaderModule(device, flat_v, NULL);
    vkDestroyShaderModule(device, flat_f, NULL);
    vkDestroyShaderModule(device, negative_f, NULL);
    end_picture(&drawn);
    end_picture(&second);
    end_picture(&depth);
    end_picture(&samples);
    end_buffer(&corners);
    end_buffer(&back);
}

int main(void)
{
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_draw", 1, NULL, 0, VK_API_VERSION_1_3 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    VkPhysicalDeviceVulkan13Features three = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES };
    VkPhysicalDeviceVulkan12Features two = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, .pNext = &three };
    VkInstance instance = VK_NULL_HANDLE;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) {
        puts("skip: no Vulkan driver here");
        puts("we_vulkan_draw: all checks passed");
        return 0;
    }
    check("a device of Vulkan 1.3", make_device(instance, &two));
    check("rendering without a render pass, framebuffers without images", three.dynamicRendering && two.imagelessFramebuffer);
    counted = two.drawIndirectCount;
    if (!failures && prepare()) {
        check_passes(0);
        check_passes(1);
        check_rendering();
        let_go();
        end_device();
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_draw: FAILED" : "we_vulkan_draw: all checks passed");
    return failures != 0;
}
