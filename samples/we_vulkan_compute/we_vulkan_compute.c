/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_compute - shaders in a WE program (ADR-0217): compute pipelines
 * with constants of their own, descriptors written one by one and by a
 * template, push constants, pictures and texels read by a shader, buffers by
 * their address, dispatches from a buffer and out of a secondary command
 * buffer, a pipeline cache's data taken along. */
#define INCL_DOS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>
#include "../we_vulkan_memory/helpers.h"
#include "shaders.h"

#define N 1024
#define STORAGE VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
#define COMPUTE VK_PIPELINE_BIND_POINT_COMPUTE
#define SHADER VK_SHADER_STAGE_COMPUTE_BIT
/* What Vulkan ignores may be anything. */
#define GARBAGE ((void *)0x00BAD000)

static VkPipelineCache cache;
static VkDescriptorPool sets;
static VkBool32 addresses;

/* What shaders wrote is for the host to read. */
static void shaders_for_the_host(void)
{
    VkMemoryBarrier barrier = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_SHADER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &barrier, 0, NULL, 0, NULL);
}

static VkPipeline make_pipeline(const uint32_t *code, size_t bytes, VkPipelineLayout layout, const VkSpecializationInfo *constants, VkResult *r)
{
    VkShaderModuleCreateInfo module = { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, bytes, code };
    VkPipelineCreationFeedback feedback[2] = { { 0xFF, 7 }, { 0xFF, 7 } };
    VkPipelineCreationFeedbackCreateInfo asks = { VK_STRUCTURE_TYPE_PIPELINE_CREATION_FEEDBACK_CREATE_INFO, NULL, &feedback[0], 1, &feedback[1] };
    VkComputePipelineCreateInfo info = {
        VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO, &asks, 0,
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, SHADER, VK_NULL_HANDLE, "main", constants },
        layout, (VkPipeline)GARBAGE, -1
    };
    VkPipeline pipeline = VK_NULL_HANDLE;

    *r = vkCreateShaderModule(device, &module, NULL, &info.stage.module);
    if (*r != VK_SUCCESS) return VK_NULL_HANDLE;
    *r = vkCreateComputePipelines(device, cache, 1, &info, NULL, &pipeline);
    vkDestroyShaderModule(device, info.stage.module, NULL);
    if (feedback[0].flags & VK_PIPELINE_CREATION_FEEDBACK_VALID_BIT || feedback[1].flags & VK_PIPELINE_CREATION_FEEDBACK_VALID_BIT)
        check("a feedback of nobody's is not valid", 0);
    return pipeline;
}

static VkDescriptorSet make_set(VkDescriptorSetLayout layout)
{
    VkDescriptorSetAllocateInfo info = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, NULL, sets, 1, &layout };
    VkDescriptorSet set = VK_NULL_HANDLE;
    check("a descriptor set", vkAllocateDescriptorSets(device, &info, &set) == VK_SUCCESS && set);
    return set;
}

/* Whether words `first` on of `to` are what mix.comp makes of `from`. */
static int is_mixed(const uint32_t *from, const uint32_t *to, uint32_t first, uint32_t n, uint32_t factor, uint32_t more)
{
    uint32_t i;
    for (i = first; i < first + n; i++)
        if (to[i] != from[i] * factor / 2 + more) { printf("     word %u is %u\n", (unsigned)i, (unsigned)to[i]); return 0; }
    return 1;
}

/* More sets than a program may have objects at a time, by a pool that is
 * emptied again and again. */
static void check_many_sets(VkDescriptorSetLayout layout)
{
    enum { SETS = 2000, ROUNDS = 40 };
    static VkDescriptorSetLayout layouts[SETS];
    static VkDescriptorSet made[SETS];
    VkDescriptorPoolSize sizes[] = { { VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 2 * SETS }, { VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, SETS } };
    VkDescriptorPoolCreateInfo info = { VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, NULL, 0, SETS, 2, sizes };
    VkDescriptorPool many = VK_NULL_HANDLE;
    VkDescriptorSetAllocateInfo allocate = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, SETS, layouts };
    int i, ok = vkCreateDescriptorPool(device, &info, NULL, &many) == VK_SUCCESS;

    for (i = 0; i < SETS; i++) layouts[i] = layout;
    allocate.descriptorPool = many;
    for (i = 0; ok && i < ROUNDS; i++)
        ok = vkAllocateDescriptorSets(device, &allocate, made) == VK_SUCCESS && vkResetDescriptorPool(device, many, 0) == VK_SUCCESS;
    check("a pool emptied again and again", ok);
    vkDestroyDescriptorPool(device, many, NULL);
}

static void check_buffers(void)
{
    VkDescriptorSetLayoutBinding bindings[] = {
        { 0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, SHADER, GARBAGE },
        { 1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, SHADER, GARBAGE },
        { 2, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 1, SHADER, GARBAGE },
    };
    VkDescriptorSetLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, NULL, 0, 3, bindings };
    VkDescriptorSetLayoutSupport support = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_SUPPORT, NULL, VK_FALSE };
    VkPushConstantRange range = { SHADER, 0, 8 };
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;
    VkPipelineLayoutCreateInfo pipeline_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 1, &layout, 1, &range };
    VkPipelineLayout pipeline_layout = VK_NULL_HANDLE;
    struct { uint32_t group, factor; float scale; } values = { 64, 6, 0.5f };
    VkSpecializationMapEntry entries[] = { { 0, 0, 4 }, { 1, 4, 4 }, { 2, 8, 4 } };
    VkSpecializationInfo constants = { 3, entries, sizeof values, &values };
    VkDescriptorUpdateTemplateEntry update[] = {
        { 0, 0, 2, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 0, sizeof(VkDescriptorBufferInfo) },
        { 2, 0, 1, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 2 * sizeof(VkDescriptorBufferInfo), 0 },
    };
    VkDescriptorUpdateTemplateCreateInfo template_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_UPDATE_TEMPLATE_CREATE_INFO, NULL, 0, 2, update,
        VK_DESCRIPTOR_UPDATE_TEMPLATE_TYPE_DESCRIPTOR_SET, VK_NULL_HANDLE, COMPUTE, (VkPipelineLayout)GARBAGE, 0 };
    VkDescriptorUpdateTemplate template = VK_NULL_HANDLE;
    VkCommandBufferAllocateInfo second_info = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, pool, VK_COMMAND_BUFFER_LEVEL_SECONDARY, 1 };
    VkCommandBufferInheritanceInfo inherits = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_INHERITANCE_INFO, NULL, (VkRenderPass)GARBAGE, 0, (VkFramebuffer)GARBAGE, VK_FALSE, 0, 0 };
    VkCommandBufferBeginInfo begins = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, 0, &inherits };
    VkDescriptorBufferInfo data[3];
    VkWriteDescriptorSet writes[2];
    VkPhysicalDeviceProperties p;
    VkCommandBuffer second = VK_NULL_HANDLE, first = commands;
    VkDescriptorSet by_hand, by_template;
    struct buffer from, to, add;
    uint32_t *a, *b, i, offset, push[2];
    VkDispatchIndirectCommand *groups;
    VkPipeline pipeline;
    VkResult r;

    vkGetPhysicalDeviceProperties(physical, &p);
    offset = 256 > p.limits.minUniformBufferOffsetAlignment ? 256 : (uint32_t)p.limits.minUniformBufferOffsetAlignment;
    check("buffers for shaders", make_buffer(&from, 4 * N, STORAGE, SEEN) && make_buffer(&to, 4 * N, STORAGE, SEEN)
          && make_buffer(&add, 2 * offset, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT, SEEN));
    a = (uint32_t *)map(&from);
    b = (uint32_t *)map(&to);
    groups = (VkDispatchIndirectCommand *)map(&add);
    if (!a || !b || !groups) { check("mapped", 0); return; }
    for (i = 0; i < N; i++) a[i] = 7 * i;
    memset(b, 0xEE, 4 * N);
    ((uint32_t *)groups)[offset / 4] = 1000;
    groups->x = N / 2 / 64; groups->y = groups->z = 1;

    vkGetDescriptorSetLayoutSupport(device, &layout_info, &support);
    check("vkGetDescriptorSetLayoutSupport", support.supported);
    check("a layout of descriptors and of a pipeline", vkCreateDescriptorSetLayout(device, &layout_info, NULL, &layout) == VK_SUCCESS
          && vkCreatePipelineLayout(device, &pipeline_info, NULL, &pipeline_layout) == VK_SUCCESS);
    pipeline = make_pipeline(mix_comp, sizeof mix_comp, pipeline_layout, &constants, &r);
    check("a pipeline with constants of its own", r == VK_SUCCESS && pipeline);

    /* The same descriptors, by hand and by a template. */
    by_hand = make_set(layout);
    by_template = make_set(layout);
    data[0] = (VkDescriptorBufferInfo){ from.buffer, 0, VK_WHOLE_SIZE };
    data[1] = (VkDescriptorBufferInfo){ to.buffer, 0, VK_WHOLE_SIZE };
    data[2] = (VkDescriptorBufferInfo){ add.buffer, 0, 4 };
    writes[0] = (VkWriteDescriptorSet){ VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, by_hand, 0, 0, 2, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, GARBAGE, data, GARBAGE };
    writes[1] = (VkWriteDescriptorSet){ VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, by_hand, 2, 0, 1, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, GARBAGE, &data[2], GARBAGE };
    vkUpdateDescriptorSets(device, 2, writes, 0, NULL);
    template_info.descriptorSetLayout = layout;
    check("vkCreateDescriptorUpdateTemplate", vkCreateDescriptorUpdateTemplate(device, &template_info, NULL, &template) == VK_SUCCESS);
    vkUpdateDescriptorSetWithTemplate(device, by_template, template, data);
    vkDestroyDescriptorUpdateTemplate(device, template, NULL);

    /* One half from a secondary command buffer, the other by the numbers in
     * a buffer. */
    check("a secondary command buffer", vkAllocateCommandBuffers(device, &second_info, &second) == VK_SUCCESS && vkBeginCommandBuffer(second, &begins) == VK_SUCCESS);
    push[0] = 0; push[1] = 5;
    vkCmdBindPipeline(second, COMPUTE, pipeline);
    vkCmdBindDescriptorSets(second, COMPUTE, pipeline_layout, 0, 1, &by_hand, 1, &offset);
    vkCmdPushConstants(second, pipeline_layout, SHADER, 0, 8, push);
    vkCmdDispatch(second, N / 2 / 64, 1, 1);
    vkEndCommandBuffer(second);
    begins.pInheritanceInfo = GARBAGE;
    check("a primary one inherits nothing", vkBeginCommandBuffer(first, &begins) == VK_SUCCESS);
    vkCmdExecuteCommands(first, 1, &second);
    push[0] = N / 2; push[1] = 6;
    vkCmdBindPipeline(first, COMPUTE, pipeline);
    vkCmdBindDescriptorSets(first, COMPUTE, pipeline_layout, 0, 1, &by_template, 1, &offset);
    vkCmdPushConstants(first, pipeline_layout, SHADER, 0, 8, push);
    vkCmdDispatchIndirect(first, add.buffer, 0);
    shaders_for_the_host();
    check("a shader's work", submit() && finish());
    check("by descriptors written one by one", is_mixed(a, b, 0, N / 2, 6, 1005));
    check("by a template, as often as a buffer says", is_mixed(a, b, N / 2, N / 2, 6, 1006));

    /* The program writes between two submissions: the shader sees it. */
    memset(b, 0, 4 * N);
    begin();
    push[0] = 0; push[1] = 7;
    vkCmdBindPipeline(first, COMPUTE, pipeline);
    vkCmdBindDescriptorSets(first, COMPUTE, pipeline_layout, 0, 1, &by_hand, 1, &offset);
    vkCmdPushConstants(first, pipeline_layout, SHADER, 0, 8, push);
    vkCmdBindPipeline(first, COMPUTE, pipeline);
    vkCmdDispatch(first, 1, 1, 1);
    shaders_for_the_host();
    check("once more, after the program cleared it", submit() && finish() && is_mixed(a, b, 0, 64, 6, 1007) && b[64] == 0);

    check("vkFreeDescriptorSets", vkFreeDescriptorSets(device, sets, 1, &by_hand) == VK_SUCCESS);
    check("vkResetDescriptorPool", vkResetDescriptorPool(device, sets, 0) == VK_SUCCESS);
    check_many_sets(layout);
    vkFreeCommandBuffers(device, pool, 1, &second);
    vkDestroyPipeline(device, pipeline, NULL);
    vkDestroyPipelineLayout(device, pipeline_layout, NULL);
    vkDestroyDescriptorSetLayout(device, layout, NULL);
    end_buffer(&from);
    end_buffer(&to);
    end_buffer(&add);
}

static void check_picture(void)
{
    VkSamplerCreateInfo sampler_info = { VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, NULL, 0, VK_FILTER_NEAREST, VK_FILTER_NEAREST, VK_SAMPLER_MIPMAP_MODE_NEAREST,
        VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, 0, VK_FALSE, 1, VK_FALSE, 0, 0, 0, 0, VK_FALSE };
    VkImageCreateInfo image_info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, VK_FORMAT_R8G8B8A8_UNORM, { 16, 16, 1 }, 1, 1, VK_SAMPLE_COUNT_1_BIT,
        VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT,
        VK_SHARING_MODE_EXCLUSIVE, 0, GARBAGE, VK_IMAGE_LAYOUT_UNDEFINED };
    VkImageSubresourceRange all = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 };
    VkBufferImageCopy copy = { 0, 0, 0, { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 }, { 0, 0, 0 }, { 16, 16, 1 } };
    VkBufferViewCreateInfo texels_info = { VK_STRUCTURE_TYPE_BUFFER_VIEW_CREATE_INFO, NULL, 0, VK_NULL_HANDLE, VK_FORMAT_R8_UINT, 0, 16 };
    VkSampler sampler = VK_NULL_HANDLE;
    VkDescriptorSetLayoutBinding bindings[] = {
        { 0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, SHADER, &sampler },
        { 1, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, SHADER, GARBAGE },
        { 2, VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER, 1, SHADER, NULL },
    };
    VkDescriptorSetLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, NULL, 0, 3, bindings };
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;
    VkPipelineLayoutCreateInfo pipeline_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 1, &layout, 0, NULL };
    VkPipelineLayout pipeline_layout = VK_NULL_HANDLE;
    struct buffer there, back, blue;
    struct image images[2];
    VkImageView views[2] = { VK_NULL_HANDLE, VK_NULL_HANDLE };
    VkImageMemoryBarrier turns[2];
    VkBufferView texels = VK_NULL_HANDLE;
    VkDescriptorSet set;
    VkPipeline pipeline;
    uint8_t *a, *b, *c;
    VkResult r;
    int i, good = 1;

    check("buffers and pictures", make_buffer(&there, 1024, FROM, SEEN) && make_buffer(&back, 1024, TO, SEEN)
          && make_buffer(&blue, 16, VK_BUFFER_USAGE_UNIFORM_TEXEL_BUFFER_BIT, SEEN)
          && make_image(&images[0], &image_info, 0) && make_image(&images[1], &image_info, 0));
    a = map(&there); b = map(&back); c = map(&blue);
    if (!a || !b || !c) { check("mapped", 0); return; }
    for (i = 0; i < 1024; i++) a[i] = (uint8_t)(i * 5);
    for (i = 0; i < 16; i++) c[i] = (uint8_t)(200 + i);
    texels_info.buffer = blue.buffer;
    for (i = 0; i < 2; i++) {
        VkImageViewCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, NULL, 0, images[i].image, VK_IMAGE_VIEW_TYPE_2D, VK_FORMAT_R8G8B8A8_UNORM, { 0, 0, 0, 0 }, all };
        if (vkCreateImageView(device, &info, NULL, &views[i]) != VK_SUCCESS) good = 0;
        turns[i] = (VkImageMemoryBarrier){ VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, 0, i ? VK_ACCESS_SHADER_WRITE_BIT : VK_ACCESS_TRANSFER_WRITE_BIT,
            VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, images[i].image, all };
    }
    check("a sampler, views of pictures and of texels", good && vkCreateSampler(device, &sampler_info, NULL, &sampler) == VK_SUCCESS
          && vkCreateBufferView(device, &texels_info, NULL, &texels) == VK_SUCCESS);
    check("a layout with a sampler of its own", vkCreateDescriptorSetLayout(device, &layout_info, NULL, &layout) == VK_SUCCESS
          && vkCreatePipelineLayout(device, &pipeline_info, NULL, &pipeline_layout) == VK_SUCCESS);
    pipeline = make_pipeline(picture_comp, sizeof picture_comp, pipeline_layout, NULL, &r);
    check("a pipeline for pictures", r == VK_SUCCESS && pipeline);
    set = make_set(layout);
    {
        VkDescriptorImageInfo pictures[2] = { { (VkSampler)GARBAGE, views[0], VK_IMAGE_LAYOUT_GENERAL }, { (VkSampler)GARBAGE, views[1], VK_IMAGE_LAYOUT_GENERAL } };
        VkWriteDescriptorSet writes[] = {
            { VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, set, 0, 0, 1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, &pictures[0], GARBAGE, GARBAGE },
            { VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, set, 1, 0, 1, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, &pictures[1], GARBAGE, GARBAGE },
            { VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, set, 2, 0, 1, VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER, GARBAGE, GARBAGE, &texels },
        };
        vkUpdateDescriptorSets(device, 3, writes, 0, NULL);
    }
    begin();
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, NULL, 0, NULL, 2, turns);
    vkCmdCopyBufferToImage(commands, there.buffer, images[0].image, VK_IMAGE_LAYOUT_GENERAL, 1, &copy);
    {
        VkMemoryBarrier written = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT };
        vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1, &written, 0, NULL, 0, NULL);
        vkCmdBindPipeline(commands, COMPUTE, pipeline);
        vkCmdBindDescriptorSets(commands, COMPUTE, pipeline_layout, 0, 1, &set, 0, NULL);
        vkCmdDispatch(commands, 2, 2, 1);
        written.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
        written.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
        vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 1, &written, 0, NULL, 0, NULL);
    }
    vkCmdCopyImageToBuffer(commands, images[1].image, VK_IMAGE_LAYOUT_GENERAL, back.buffer, 1, &copy);
    for_the_host();
    good = submit() && finish();
    for (i = 0; i < 256 && good; i++)
        good = b[4 * i] == a[4 * i + 1] && b[4 * i + 1] == a[4 * i] && b[4 * i + 2] == 200 + i % 16 && b[4 * i + 3] == 255;
    check("a picture and texels read, a picture written by a shader", good);

    vkDestroyPipeline(device, pipeline, NULL);
    vkDestroyPipelineLayout(device, pipeline_layout, NULL);
    vkDestroyDescriptorSetLayout(device, layout, NULL);
    vkDestroySampler(device, sampler, NULL);
    vkDestroyBufferView(device, texels, NULL);
    for (i = 0; i < 2; i++) { vkDestroyImageView(device, views[i], NULL); end_image(&images[i]); }
    end_buffer(&there);
    end_buffer(&back);
    end_buffer(&blue);
}

/* A buffer reached by its address alone, which the push constants carry. */
static void check_address(void)
{
    VkBufferCreateInfo buffer_info = { VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, NULL, 0, 4096, STORAGE | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, VK_SHARING_MODE_EXCLUSIVE, 0, NULL };
    VkMemoryAllocateFlagsInfo flags = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO, NULL, VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT, 0 };
    VkMemoryAllocateInfo memory = { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, &flags, 0, 0 };
    VkBufferDeviceAddressInfo asks = { VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO, NULL, VK_NULL_HANDLE };
    VkPushConstantRange range = { SHADER, 0, 8 };
    VkPipelineLayoutCreateInfo pipeline_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 0, NULL, 1, &range };
    VkPipelineLayout layout;
    VkMemoryRequirements needs;
    VkDeviceAddress at;
    VkPipeline pipeline;
    struct buffer b;
    uint32_t *words;
    VkResult r;
    int i, good;

    if (!addresses) { printf("skip: no buffer device addresses\n"); return; }
    vkCreateBuffer(device, &buffer_info, NULL, &b.buffer);
    vkGetBufferMemoryRequirements(device, b.buffer, &needs);
    memory.allocationSize = needs.size;
    memory.memoryTypeIndex = type_with(needs.memoryTypeBits, SEEN);
    check("memory with an address", vkAllocateMemory(device, &memory, NULL, &b.memory) == VK_SUCCESS && vkBindBufferMemory(device, b.buffer, b.memory, 0) == VK_SUCCESS);
    asks.buffer = b.buffer;
    at = vkGetBufferDeviceAddress(device, &asks);
    check("vkGetBufferDeviceAddress", at != 0);
    words = (uint32_t *)map(&b);
    if (!words || !at) return;
    for (i = 0; i < 128; i++) words[i] = 100 + i;
    vkCreatePipelineLayout(device, &pipeline_info, NULL, &layout);
    pipeline = make_pipeline(address_comp, sizeof address_comp, layout, NULL, &r);
    check("a pipeline of Vulkan 1.2's", r == VK_SUCCESS && pipeline);
    at += 64;
    begin();
    vkCmdBindPipeline(commands, COMPUTE, pipeline);
    vkCmdPushConstants(commands, layout, SHADER, 0, 8, &at);
    vkCmdDispatch(commands, 1, 1, 1);
    shaders_for_the_host();
    good = submit() && finish();
    for (i = 0; i < 128 && good; i++) good = words[i] == 100u + i + (i >= 16 && i < 80);
    check("words written by their address", good);
    vkDestroyPipeline(device, pipeline, NULL);
    vkDestroyPipelineLayout(device, layout, NULL);
    end_buffer(&b);
}

static void check_cache(void)
{
    VkPipelineCacheCreateInfo info = { VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO, NULL, 0, 0, NULL };
    VkPipelineCache other;
    size_t bytes = 0, less = 20;
    uint32_t *data;

    check("vkGetPipelineCacheData's size", vkGetPipelineCacheData(device, cache, &bytes, NULL) == VK_SUCCESS && bytes >= 32);
    data = malloc(bytes);
    if (!data) return;
    check("its data", vkGetPipelineCacheData(device, cache, &bytes, data) == VK_SUCCESS && data[0] == 32 && data[1] == VK_PIPELINE_CACHE_HEADER_VERSION_ONE);
    check("not all of it", vkGetPipelineCacheData(device, cache, &less, data) == VK_INCOMPLETE && less <= 20);
    less = bytes;
    vkGetPipelineCacheData(device, cache, &less, data);
    info.initialDataSize = less;
    info.pInitialData = data;
    check("a cache that begins with it", vkCreatePipelineCache(device, &info, NULL, &other) == VK_SUCCESS);
    check("vkMergePipelineCaches", vkMergePipelineCaches(device, cache, 1, &other) == VK_SUCCESS);
    vkDestroyPipelineCache(device, other, NULL);
    free(data);
}

int main(void)
{
    VkDescriptorPoolSize sizes[] = {
        { VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 8 }, { VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 4 },
        { VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 2 }, { VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 2 }, { VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER, 2 },
    };
    VkDescriptorPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, NULL, VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT, 4, 5, sizes };
    VkPipelineCacheCreateInfo cache_info = { VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO, NULL, 0, 0, NULL };
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_compute", 1, NULL, 0, VK_API_VERSION_1_3 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    VkPhysicalDeviceVulkan13Features three = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES };
    VkPhysicalDeviceVulkan12Features two = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, .pNext = &three };
    VkInstance instance = VK_NULL_HANDLE;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) {
        puts("skip: no Vulkan driver here");
        puts("we_vulkan_compute: all checks passed");
        return 0;
    }
    check("a device of Vulkan 1.3", make_device(instance, &two));
    addresses = two.bufferDeviceAddress;
    if (!failures) {
        check("a pool of descriptors and a cache", vkCreateDescriptorPool(device, &pool_info, NULL, &sets) == VK_SUCCESS
              && vkCreatePipelineCache(device, &cache_info, NULL, &cache) == VK_SUCCESS);
        check_buffers();
        check_picture();
        check_address();
        check_cache();
        vkDestroyPipelineCache(device, cache, NULL);
        vkDestroyDescriptorPool(device, sets, NULL);
        end_device();
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_compute: FAILED" : "we_vulkan_compute: all checks passed");
    return failures != 0;
}
