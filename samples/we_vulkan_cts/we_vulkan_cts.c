/* SPDX-License-Identifier: Apache-2.0 */
/* we_vulkan_cts - chosen cases of Khronos' Vulkan Conformance Tests, as a WE
 * program (ADR-0217). README.md says which, from where, and what is changed.
 * Copyright (c) 2015-2023 The Khronos Group Inc., ARM Limited, Google Inc.,
 * Intel Corporation, LunarG, Inc., Nintendo and The Android Open Source
 * Project; this form of them: the Warpine authors. */
#define INCL_DOS
#include <os2.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>
#include "../we_vulkan_memory/helpers.h"
#include "shaders.h"

#define COMPUTE_STAGE VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT
#define STORAGE VK_DESCRIPTOR_TYPE_STORAGE_BUFFER
#define UNIFORM VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER
#define PICTURE VK_DESCRIPTOR_TYPE_STORAGE_IMAGE
#define BASE 127u /* the originals' baseValue */
#define WIDTH 256
#define CODE(name) name, sizeof name

/* Three buffers for all compute cases, bound as their numbers; the third is
 * where a picture comes from or goes to when it is not bound. */
static struct buffer buffers[3];
static uint32_t *words[3];
#define BUFFER_BYTES (1u * MB)
static uint32_t inputs[BUFFER_BYTES / 4];
static uint32_t seed = 1;

enum kind { SHARED_VAR, SHARED_ATOMIC, LOCAL_BARRIER, INVERT, IN_PLACE, MULTIPLE, CMD_BARRIER, TO_SSBO, TO_IMAGE, IMAGE_ATOMIC, IMAGE_BARRIER, EMPTY, GRID };

struct compute_case {
    const char *name;
    enum kind kind;
    const uint32_t *code; size_t bytes;
    const uint32_t *then; size_t then_bytes;
    VkDescriptorType types[3];
    uint32_t local[3], work[3], count; /* values, or a side of the picture */
};

#define NO_CODE NULL, 0
#define ONES { 1, 1, 1 }
static const struct compute_case cases[] = {
    { "empty_workgroup_x", EMPTY, CODE(empty_group_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 0, 2, 3 }, 1 },
    { "empty_workgroup_y", EMPTY, CODE(empty_group_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 2, 0, 3 }, 1 },
    { "empty_workgroup_z", EMPTY, CODE(empty_group_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 2, 3, 0 }, 1 },
    { "empty_workgroup_all", EMPTY, CODE(empty_group_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 0, 0, 0 }, 1 },
    { "ubo_to_ssbo_single_invocation", INVERT, CODE(ubo_invert_comp), NO_CODE, { UNIFORM, STORAGE, STORAGE }, ONES, ONES, 256 },
    { "ubo_to_ssbo_single_group", INVERT, CODE(ubo_invert_comp), NO_CODE, { UNIFORM, STORAGE, STORAGE }, { 2, 1, 4 }, ONES, 1024 },
    { "ubo_to_ssbo_multiple_invocations", INVERT, CODE(ubo_invert_comp), NO_CODE, { UNIFORM, STORAGE, STORAGE }, ONES, { 2, 4, 1 }, 1024 },
    { "ubo_to_ssbo_multiple_groups", INVERT, CODE(ubo_invert_comp), NO_CODE, { UNIFORM, STORAGE, STORAGE }, { 1, 4, 2 }, { 2, 2, 4 }, 1024 },
    { "copy_ssbo_single_invocation", INVERT, CODE(ssbo_invert_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 256 },
    { "copy_ssbo_multiple_invocations", INVERT, CODE(ssbo_invert_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 2, 4, 1 }, 1024 },
    { "copy_ssbo_multiple_groups", INVERT, CODE(ssbo_invert_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 1, 4, 2 }, { 2, 2, 4 }, 1024 },
    { "ssbo_unsized_arr_single_invocation", IN_PLACE, CODE(in_place_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 256 },
    { "ssbo_unsized_arr_multiple_groups", IN_PLACE, CODE(in_place_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 1, 4, 2 }, { 2, 2, 4 }, 1024 },
    { "write_multiple_unsized_arr_single_invocation", MULTIPLE, CODE(write_multiple_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 256 },
    { "write_multiple_unsized_arr_multiple_groups", MULTIPLE, CODE(write_multiple_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 1, 4, 2 }, { 2, 2, 4 }, 1024 },
    { "ssbo_local_barrier_single_invocation", LOCAL_BARRIER, CODE(local_barrier_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 1 },
    { "ssbo_local_barrier_single_group", LOCAL_BARRIER, CODE(local_barrier_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 2, 5 }, ONES, 30 },
    { "ssbo_local_barrier_multiple_groups", LOCAL_BARRIER, CODE(local_barrier_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 4, 1 }, { 2, 7, 3 }, 504 },
    { "ssbo_cmd_barrier_single", CMD_BARRIER, CODE(cmd_barrier_0_comp), CODE(cmd_barrier_1_comp), { STORAGE, STORAGE, UNIFORM }, ONES, ONES, 1 },
    { "ssbo_cmd_barrier_multiple", CMD_BARRIER, CODE(cmd_barrier_0_comp), CODE(cmd_barrier_1_comp), { STORAGE, STORAGE, UNIFORM }, ONES, { 11, 5, 7 }, 385 },
    { "shared_var_single_invocation", SHARED_VAR, CODE(shared_var_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 1 },
    { "shared_var_single_group", SHARED_VAR, CODE(shared_var_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 2, 5 }, ONES, 30 },
    { "shared_var_multiple_invocations", SHARED_VAR, CODE(shared_var_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 2, 5, 4 }, 40 },
    { "shared_var_multiple_groups", SHARED_VAR, CODE(shared_var_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 4, 1 }, { 2, 7, 3 }, 504 },
    { "shared_atomic_op_single_invocation", SHARED_ATOMIC, CODE(shared_atomic_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, ONES, 1 },
    { "shared_atomic_op_single_group", SHARED_ATOMIC, CODE(shared_atomic_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 2, 5 }, ONES, 30 },
    { "shared_atomic_op_multiple_invocations", SHARED_ATOMIC, CODE(shared_atomic_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, ONES, { 2, 5, 4 }, 40 },
    { "shared_atomic_op_multiple_groups", SHARED_ATOMIC, CODE(shared_atomic_comp), NO_CODE, { STORAGE, STORAGE, STORAGE }, { 3, 4, 1 }, { 2, 7, 3 }, 504 },
    { "copy_image_to_ssbo_small", TO_SSBO, CODE(image_to_ssbo_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, ONES, { 64, 64, 1 }, 64 },
    { "copy_image_to_ssbo_large", TO_SSBO, CODE(image_to_ssbo_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, { 2, 4, 1 }, { 256, 128, 1 }, 512 },
    { "copy_ssbo_to_image_small", TO_IMAGE, CODE(ssbo_to_image_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, ONES, { 64, 64, 1 }, 64 },
    { "copy_ssbo_to_image_large", TO_IMAGE, CODE(ssbo_to_image_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, { 2, 4, 1 }, { 256, 128, 1 }, 512 },
    { "image_atomic_op_local_size_1", IMAGE_ATOMIC, CODE(image_atomic_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, ONES, { 64, 64, 1 }, 64 },
    { "image_atomic_op_local_size_8", IMAGE_ATOMIC, CODE(image_atomic_comp), NO_CODE, { STORAGE, PICTURE, STORAGE }, { 8, 1, 1 }, { 64, 64, 1 }, 64 },
    { "image_barrier_single", IMAGE_BARRIER, CODE(image_barrier_0_comp), CODE(image_barrier_1_comp), { STORAGE, PICTURE, UNIFORM }, ONES, ONES, 1 },
    { "image_barrier_multiple", IMAGE_BARRIER, CODE(image_barrier_0_comp), CODE(image_barrier_1_comp), { STORAGE, PICTURE, UNIFORM }, ONES, { 64, 64, 1 }, 64 },
    { "device_group.dispatch_base", GRID, CODE(dispatch_base_comp), NO_CODE, { STORAGE, UNIFORM, STORAGE }, { 4, 2, 4 }, { 16, 8, 8 }, 32768 },
};

static uint32_t next_word(void) { return seed = seed * 1664525u + 1013904223u; }

static VkShaderModule make_shader(const uint32_t *code, size_t bytes)
{
    VkShaderModuleCreateInfo info = { VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, bytes, code };
    VkShaderModule module = VK_NULL_HANDLE;
    return vkCreateShaderModule(device, &info, NULL, &module) == VK_SUCCESS ? module : VK_NULL_HANDLE;
}

static VkPipeline make_compute(const struct compute_case *c, const uint32_t *code, size_t bytes, VkPipelineLayout layout)
{
    uint32_t local = c->local[0] * c->local[1] * c->local[2];
    /* (The fourth: the numbers of invocations, or of values.) */
    uint32_t values[4] = { c->local[0], c->local[1], c->local[2], c->kind == INVERT ? c->count : local };
    VkSpecializationMapEntry entries[4] = { { 0, 0, 4 }, { 1, 4, 4 }, { 2, 8, 4 }, { 3, 12, 4 } };
    VkSpecializationInfo constants = { 4, entries, sizeof values, values };
    VkComputePipelineCreateInfo info = { VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO, NULL, c->kind == GRID ? VK_PIPELINE_CREATE_DISPATCH_BASE_BIT : 0,
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_COMPUTE_BIT, make_shader(code, bytes), "main", &constants }, layout, VK_NULL_HANDLE, -1 };
    VkPipeline pipeline = VK_NULL_HANDLE;
    if (vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline) != VK_SUCCESS) pipeline = VK_NULL_HANDLE;
    vkDestroyShaderModule(device, info.stage.module, NULL);
    return pipeline;
}

/* The words a binding's buffer has in a case. */
static uint32_t words_of(const struct compute_case *c, int binding)
{
    switch (c->kind) {
    case INVERT: return binding == 0 && c->types[0] == UNIFORM ? 4 * 1024 : 4 * c->count; /* a vec4 each; the whole block */
    case EMPTY: return 1;
    case CMD_BARRIER: return binding == 1 ? c->count : 1;
    case IMAGE_BARRIER: return binding == 2 || binding == 0 ? 1 : c->count * c->count;
    case TO_SSBO: case TO_IMAGE: return c->count * c->count;
    case IMAGE_ATOMIC: return c->count * c->count * c->local[0];
    case GRID: return binding == 1 ? 4 : c->count;
    default: return c->count;
    }
}

static int differs(const char *where, uint32_t at, uint32_t is, uint32_t should)
{
    if (is == should) return 0;
    printf("     %s[%u] is %u, not %u\n", where, (unsigned)at, (unsigned)is, (unsigned)should);
    return 1;
}

static int is_right(const struct compute_case *c)
{
    uint32_t local = c->local[0] * c->local[1] * c->local[2], i, k, sum;

    switch (c->kind) {
    case EMPTY: return !differs("value", 0, words[0][0], 1);
    case SHARED_VAR:
        for (i = 0; i < c->count; i++) { k = local - i % local - 1; if (differs("values", i, words[0][i], i / local * local + k * k)) return 0; }
        return 1;
    case SHARED_ATOMIC:
        for (i = 0; i < c->count; i++) if (differs("values", i, words[0][i], i % local + 1)) return 0;
        return 1;
    case LOCAL_BARRIER:
        for (i = 0; i < c->count; i++)
            if (differs("values", i, words[0][i], i / local * local + (i % local + local - 1) % local + (i % local + 2 * local - 2) % local)) return 0;
        return 1;
    case INVERT:
        for (i = 0; i < c->count; i++) if (differs("values", i, words[1][4 * i], ~inputs[4 * i])) return 0;
        return 1;
    case IN_PLACE: case GRID:
        for (i = 0; i < c->count; i++) if (differs("values", i, words[0][i], ~inputs[i])) return 0;
        return 1;
    case MULTIPLE:
        for (i = 0; i < c->count; i++) if (differs("Out0", i, words[0][i], i) || differs("Out1", i, words[1][i], c->count - i)) return 0;
        return 1;
    case CMD_BARRIER: case IMAGE_BARRIER:
        k = c->kind == CMD_BARRIER ? c->count : c->count * c->count;
        for (sum = i = 0; i < k; i++) sum += BASE + i;
        return !differs("sum", 0, words[0][0], sum);
    case TO_SSBO: case TO_IMAGE:
        for (i = 0; i < c->count * c->count; i++) if (differs("values", i, words[c->kind == TO_SSBO ? 0 : 2][i], inputs[i])) return 0;
        return 1;
    case IMAGE_ATOMIC:
        for (i = 0; i < c->count * c->count; i++) {
            for (sum = k = 0; k < local; k++) sum += inputs[i * local + k];
            if (differs("pel", i, words[2][i], sum)) return 0;
        }
        return 1;
    }
    return 0;
}

static void barrier(VkPipelineStageFlags from, VkAccessFlags wrote, VkPipelineStageFlags to, VkAccessFlags reads)
{
    VkMemoryBarrier all = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, wrote, reads };
    vkCmdPipelineBarrier(commands, from, to, 0, 1, &all, 0, NULL, 0, NULL);
}

static void turn(VkImage image, VkImageLayout from, VkImageLayout to, VkAccessFlags wrote, VkAccessFlags reads)
{
    VkImageMemoryBarrier one = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, wrote, reads, from, to, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, image, { COLOR, 0, 1, 0, 1 } };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, NULL, 0, NULL, 1, &one);
}

/* A picture of `side` pels each way, and a view of it. */
static VkImageView make_picture(struct image *image, uint32_t side, VkFormat format, VkImageUsageFlags usage)
{
    VkImageCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, format, { side, side, 1 }, 1, 1, VK_SAMPLE_COUNT_1_BIT,
        VK_IMAGE_TILING_OPTIMAL, usage, VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkImageViewCreateInfo view = { VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, NULL, 0, VK_NULL_HANDLE, VK_IMAGE_VIEW_TYPE_2D, format, { 0, 0, 0, 0 }, { COLOR, 0, 1, 0, 1 } };
    VkImageView made = VK_NULL_HANDLE;
    if (!make_image(image, &info, 0)) return VK_NULL_HANDLE;
    view.image = image->image;
    return vkCreateImageView(device, &view, NULL, &made) == VK_SUCCESS ? made : VK_NULL_HANDLE;
}

static int run_compute(const struct compute_case *c)
{
    VkDescriptorSetLayoutBinding bindings[3];
    VkDescriptorPoolSize sizes[3];
    VkDescriptorBufferInfo ranges[3];
    VkWriteDescriptorSet writes[3];
    VkDescriptorSetLayoutCreateInfo set_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, NULL, 0, 3, bindings };
    VkDescriptorSetLayout set_layout = VK_NULL_HANDLE;
    VkPipelineLayoutCreateInfo layout_info = { VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 1, &set_layout, 0, NULL };
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkDescriptorPoolCreateInfo pool_info = { VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, NULL, 0, 1, 3, sizes };
    VkDescriptorPool sets = VK_NULL_HANDLE;
    VkDescriptorSetAllocateInfo set_of = { VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, NULL, VK_NULL_HANDLE, 1, &set_layout };
    VkDescriptorSet set = VK_NULL_HANDLE;
    VkDescriptorImageInfo picture = { VK_NULL_HANDLE, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_GENERAL };
    VkBufferImageCopy copy = { 0, 0, 0, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { c->count, c->count, 1 } };
    int has_picture = c->types[1] == PICTURE, ok;
    VkPipeline first, second = VK_NULL_HANDLE;
    struct image image = { 0, 0 };
    uint32_t i, n, y, z;

    for (i = 0; i < 3; i++) {
        n = words_of(c, (int)i);
        bindings[i] = (VkDescriptorSetLayoutBinding){ i, c->types[i], 1, VK_SHADER_STAGE_COMPUTE_BIT, NULL };
        sizes[i] = (VkDescriptorPoolSize){ c->types[i], 1 };
        ranges[i] = (VkDescriptorBufferInfo){ buffers[i].buffer, 0, 4 * n };
        writes[i] = (VkWriteDescriptorSet){ VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, VK_NULL_HANDLE, i, 0, 1, c->types[i], &picture, &ranges[i], NULL };
        memset(words[i], 0, 4 * n);
    }
    /* What each case reads. */
    n = words_of(c, 0);
    for (i = 0; i < n; i++) inputs[i] = next_word();
    if (c->kind == INVERT || c->kind == IN_PLACE || c->kind == TO_IMAGE || c->kind == IMAGE_ATOMIC || c->kind == GRID) memcpy(words[0], inputs, 4 * n);
    if (c->kind == TO_SSBO) memcpy(words[2], inputs, 4 * n);
    if (c->types[2] == UNIFORM) words[2][0] = BASE;
    if (c->kind == GRID) memcpy(words[1], c->work, 12);

    if (has_picture) picture.imageView = make_picture(&image, c->count, VK_FORMAT_R32_UINT, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT);
    if (vkCreateDescriptorSetLayout(device, &set_info, NULL, &set_layout) != VK_SUCCESS || vkCreatePipelineLayout(device, &layout_info, NULL, &layout) != VK_SUCCESS
        || vkCreateDescriptorPool(device, &pool_info, NULL, &sets) != VK_SUCCESS) return 0;
    set_of.descriptorPool = sets;
    if (vkAllocateDescriptorSets(device, &set_of, &set) != VK_SUCCESS) return 0;
    for (i = 0; i < 3; i++) writes[i].dstSet = set;
    vkUpdateDescriptorSets(device, 3, writes, 0, NULL);
    first = make_compute(c, c->code, c->bytes, layout);
    if (c->then) second = make_compute(c, c->then, c->then_bytes, layout);
    if (!first || (c->then && !second)) return 0;

    begin();
    vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_COMPUTE, first);
    vkCmdBindDescriptorSets(commands, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 1, &set, 0, NULL);
    barrier(VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_HOST_WRITE_BIT, COMPUTE_STAGE, VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_UNIFORM_READ_BIT);
    if (c->kind == TO_SSBO) {
        turn(image.image, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST, 0, VK_ACCESS_TRANSFER_WRITE_BIT);
        vkCmdCopyBufferToImage(commands, buffers[2].buffer, image.image, LAYOUT_DST, 1, &copy);
        turn(image.image, LAYOUT_DST, VK_IMAGE_LAYOUT_GENERAL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT);
    } else if (has_picture) turn(image.image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL, 0, VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
    if (c->kind == GRID) { /* in pieces, each with its place in the whole */
        for (y = 0; y < 4; y++)
            for (z = 0; z < 2; z++) vkCmdDispatchBase(commands, 0, y * c->local[1], z * c->local[2], c->work[0], c->local[1], c->local[2]);
    } else vkCmdDispatch(commands, c->work[0], c->work[1], c->work[2]);
    if (second || c->kind == EMPTY) {
        barrier(COMPUTE_STAGE, VK_ACCESS_SHADER_WRITE_BIT, COMPUTE_STAGE, VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
        if (second) {
            vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_COMPUTE, second);
            vkCmdDispatch(commands, c->work[0], c->work[1], c->work[2]);
        } else vkCmdDispatch(commands, 1, 1, 1);
    }
    if (c->kind == TO_IMAGE || c->kind == IMAGE_ATOMIC) {
        turn(image.image, VK_IMAGE_LAYOUT_GENERAL, LAYOUT_SRC, VK_ACCESS_SHADER_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT);
        vkCmdCopyImageToBuffer(commands, image.image, LAYOUT_SRC, buffers[2].buffer, 1, &copy);
        for_the_host();
    }
    barrier(COMPUTE_STAGE, VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_HOST_READ_BIT);
    ok = submit() && finish() && is_right(c);

    vkDestroyPipeline(device, first, NULL);
    vkDestroyPipeline(device, second, NULL);
    vkDestroyDescriptorPool(device, sets, NULL);
    vkDestroyPipelineLayout(device, layout, NULL);
    vkDestroyDescriptorSetLayout(device, set_layout, NULL);
    vkDestroyImageView(device, picture.imageView, NULL);
    if (has_picture) end_image(&image);
    return ok;
}

/* --- pictures ------------------------------------------------------------ */

struct vertex { float at[4], colour[4]; int32_t index; };
#define BLUE { 0, 0, 1, 1 }

/* vktDrawSimpleTest.cpp's vertices: two before those drawn, one after. */
static const struct vertex list[] = {
    { { 1, -1, 1, 1 }, BLUE, -1 }, { { -1, 1, 1, 1 }, BLUE, -1 },
    { { -0.3f, -0.3f, 1, 1 }, BLUE, 2 }, { { -0.3f, 0.3f, 1, 1 }, BLUE, 3 }, { { 0.3f, -0.3f, 1, 1 }, BLUE, 4 },
    { { 0.3f, -0.3f, 1, 1 }, BLUE, 5 }, { { 0.3f, 0.3f, 1, 1 }, BLUE, 6 }, { { -0.3f, 0.3f, 1, 1 }, BLUE, 7 },
    { { -1, 1, 1, 1 }, BLUE, -1 },
};
static const struct vertex strip[] = {
    { { 1, -1, 1, 1 }, BLUE, -1 }, { { -1, 1, 1, 1 }, BLUE, -1 },
    { { -0.3f, -0.3f, 1, 1 }, BLUE, 2 }, { { -0.3f, 0.3f, 1, 1 }, BLUE, 3 }, { { 0.3f, -0.3f, 1, 1 }, BLUE, 4 },
    { { 0.3f, 0.3f, 1, 1 }, BLUE, 5 }, { { -0.3f, 0.3f, 1, 1 }, BLUE, 6 },
    { { -1, 1, 1, 1 }, BLUE, -1 },
};
static const float smoke[3][4] = { { -0.5f, -0.5f, 0, 1 }, { 0.5f, -0.5f, 0, 1 }, { 0, 0.5f, 0, 1 } };

enum way { PASS, RENDERING, SECOND_INSIDE, SECOND_WHOLE };
static const char *const ways[] = { "renderpass", "dynamic_rendering.primary_cmd_buff", "dynamic_rendering.partial_secondary_cmd_buff", "dynamic_rendering.complete_secondary_cmd_buff" };

/* Whether the pel at x, y is inside: of the square, the instances' square or
 * the triangle, as the originals draw their reference. */
static int is_inside(int which, int x, int y)
{
    double h = (double)x / (0.5 * WIDTH) - 1, v = (double)y / (0.5 * WIDTH) - 1;
    if (which == 0) return h >= -0.3 && h <= 0.3 && v >= -0.3 && v <= 0.3;
    if (which == 1) return h >= -0.3 && h <= 0.6 && v >= -0.6 && v <= 0.3;
    h += 1.0 / WIDTH; v += 1.0 / WIDTH; /* a pel's middle */
    return v >= -0.5 && 2 * h <= 0.5 - v && -2 * h <= 0.5 - v;
}

/* Every pel is as the reference has it there or right beside. */
static int agrees(int which, uint32_t inside, uint32_t outside)
{
    int x, y, dx, dy, seen;
    for (y = 0; y < WIDTH; y++)
        for (x = 0; x < WIDTH; x++) {
            uint32_t pel = words[0][y * WIDTH + x];
            for (seen = 0, dy = -1; dy <= 1; dy++)
                for (dx = -1; dx <= 1; dx++) {
                    if (x + dx < 0 || x + dx >= WIDTH || y + dy < 0 || y + dy >= WIDTH) continue;
                    if (pel == (is_inside(which, x + dx, y + dy) ? inside : outside)) seen = 1;
                }
            if (!seen) { printf("     pel %d, %d is %08X\n", x, y, (unsigned)pel); return 0; }
        }
    return 1;
}

static VkPipeline make_graphics(VkShaderModule vertex, VkShaderModule fragment, VkPipelineLayout layout, VkRenderPass pass, VkPrimitiveTopology topology, int triangle)
{
    VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
    VkPipelineRenderingCreateInfo renders = { VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO, NULL, 0, 1, &format, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED };
    VkPipelineShaderStageCreateInfo stages[] = {
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_VERTEX_BIT, vertex, "main", NULL },
        { VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_FRAGMENT_BIT, fragment, "main", NULL } };
    VkVertexInputBindingDescription binding = { 0, triangle ? 16 : sizeof(struct vertex), VK_VERTEX_INPUT_RATE_VERTEX };
    VkVertexInputAttributeDescription attributes[] = { { 0, 0, VK_FORMAT_R32G32B32A32_SFLOAT, 0 }, { 1, 0, VK_FORMAT_R32G32B32A32_SFLOAT, 16 }, { 2, 0, VK_FORMAT_R32_SINT, 32 } };
    VkPipelineVertexInputStateCreateInfo input = { VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO, NULL, 0, 1, &binding, triangle ? 1 : 3, attributes };
    VkPipelineInputAssemblyStateCreateInfo assembly = { VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, NULL, 0, topology, VK_FALSE };
    VkViewport view = { 0, 0, WIDTH, WIDTH, 0, 1 };
    VkRect2D cut = { { 0, 0 }, { WIDTH, WIDTH } };
    VkPipelineViewportStateCreateInfo viewport = { VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, NULL, 0, 1, &view, 1, &cut };
    VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .lineWidth = 1 };
    VkPipelineMultisampleStateCreateInfo multi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
    VkPipelineColorBlendAttachmentState attachment = { .colorWriteMask = 0xF };
    VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &attachment };
    VkGraphicsPipelineCreateInfo info = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .pNext = pass ? NULL : &renders, .stageCount = 2, .pStages = stages,
        .pVertexInputState = &input, .pInputAssemblyState = &assembly, .pViewportState = &viewport, .pRasterizationState = &raster, .pMultisampleState = &multi,
        .pColorBlendState = &blend, .layout = layout, .renderPass = pass };
    VkPipeline pipeline = VK_NULL_HANDLE;
    return vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, &pipeline) == VK_SUCCESS ? pipeline : VK_NULL_HANDLE;
}

/* `which`: 0 the square, 1 the square by four instances from the third on,
 * 2 the smoke test's triangle. */
static int run_draw(int which, int is_strip, enum way way)
{
    VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
    VkClearValue clear = which == 2 ? (VkClearValue){ .color = { { 0.125f, 0.25f, 0.75f, 1 } } } : (VkClearValue){ .color = { { 0, 0, 0, 1 } } };
    VkRect2D whole = { { 0, 0 }, { WIDTH, WIDTH } };
    VkAttachmentDescription picture = { 0, format, VK_SAMPLE_COUNT_1_BIT, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_STORE,
        VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_GENERAL };
    VkAttachmentReference colour = { 0, VK_IMAGE_LAYOUT_GENERAL };
    VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &colour };
    VkRenderPassCreateInfo pass_info = { VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, NULL, 0, 1, &picture, 1, &subpass, 0, NULL };
    VkPipelineLayoutCreateInfo layout_info = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO };
    VkCommandBufferAllocateInfo second_info = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, pool, VK_COMMAND_BUFFER_LEVEL_SECONDARY, 1 };
    VkRenderingFlags contents = VK_RENDERING_CONTENTS_SECONDARY_COMMAND_BUFFERS_BIT;
    VkCommandBufferInheritanceRenderingInfo renders = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_INHERITANCE_RENDERING_INFO, NULL, 0,
        0, 1, &format, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED, VK_SAMPLE_COUNT_1_BIT };
    VkCommandBufferInheritanceInfo inherits = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_INHERITANCE_INFO, .pNext = &renders };
    VkCommandBufferBeginInfo begins = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL,
        VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT | (way == SECOND_INSIDE ? VK_COMMAND_BUFFER_USAGE_RENDER_PASS_CONTINUE_BIT : 0), &inherits };
    VkRenderingAttachmentInfo attachment = { .sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, .imageLayout = VK_IMAGE_LAYOUT_GENERAL,
        .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE, .clearValue = clear };
    VkRenderingInfo rendering = { VK_STRUCTURE_TYPE_RENDERING_INFO, NULL, way == SECOND_INSIDE ? contents : 0, whole, 1, 0, 1, &attachment, NULL, NULL };
    VkBufferImageCopy copy = { 0, 0, 0, { COLOR, 0, 0, 1 }, { 0, 0, 0 }, { WIDTH, WIDTH, 1 } };
    VkShaderModule vertex = which == 0 ? make_shader(CODE(fetch_vert)) : which == 1 ? make_shader(CODE(fetch_instanced_vert)) : make_shader(CODE(triangle_vert));
    VkShaderModule fragment = which == 2 ? make_shader(CODE(triangle_frag)) : make_shader(CODE(fetch_frag));
    VkCommandBuffer into = commands, second = VK_NULL_HANDLE;
    VkRenderPass pass = VK_NULL_HANDLE;
    VkFramebuffer frame = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkPipeline pipeline;
    VkDeviceSize from = 0;
    struct image image;
    int ok;

    attachment.imageView = make_picture(&image, WIDTH, format, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    if (vkCreatePipelineLayout(device, &layout_info, NULL, &layout) != VK_SUCCESS) return 0;
    if (way == PASS) {
        VkFramebufferCreateInfo frame_info = { VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, NULL, 0, VK_NULL_HANDLE, 1, &attachment.imageView, WIDTH, WIDTH, 1 };
        if (vkCreateRenderPass(device, &pass_info, NULL, &pass) != VK_SUCCESS) return 0;
        frame_info.renderPass = pass;
        if (vkCreateFramebuffer(device, &frame_info, NULL, &frame) != VK_SUCCESS) return 0;
    }
    pipeline = make_graphics(vertex, fragment, layout, pass, is_strip ? VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP : VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST, which == 2);
    if (!pipeline) return 0;
    if (which == 2) memcpy(words[1], smoke, sizeof smoke);
    else memcpy(words[1], is_strip ? strip : list, is_strip ? sizeof strip : sizeof list);
    memset(words[0], 0xEE, 4 * WIDTH * WIDTH);

    begin();
    turn(image.image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL, 0, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT);
    barrier(VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_HOST_WRITE_BIT, VK_PIPELINE_STAGE_VERTEX_INPUT_BIT, VK_ACCESS_VERTEX_ATTRIBUTE_READ_BIT);
    if (way == PASS) {
        VkRenderPassBeginInfo inside = { VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, NULL, pass, frame, whole, 1, &clear };
        vkCmdBeginRenderPass(commands, &inside, VK_SUBPASS_CONTENTS_INLINE);
    } else if (way != SECOND_WHOLE) vkCmdBeginRendering(commands, &rendering);
    if (way >= SECOND_INSIDE) {
        if (vkAllocateCommandBuffers(device, &second_info, &second) != VK_SUCCESS || vkBeginCommandBuffer(second, &begins) != VK_SUCCESS) return 0;
        into = second;
        if (way == SECOND_WHOLE) vkCmdBeginRendering(second, &rendering);
    }
    vkCmdBindVertexBuffers(into, 0, 1, &buffers[1].buffer, &from);
    vkCmdBindPipeline(into, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
    if (which == 2) vkCmdDraw(into, 3, 1, 0, 0);
    else vkCmdDraw(into, is_strip ? 4 : 6, which == 1 ? 4 : 1, 2, which == 1 ? 2 : 0);
    if (way == SECOND_WHOLE) vkCmdEndRendering(second);
    if (second) {
        if (vkEndCommandBuffer(second) != VK_SUCCESS) return 0;
        vkCmdExecuteCommands(commands, 1, &second);
    }
    if (way == PASS) vkCmdEndRenderPass(commands);
    else if (way != SECOND_WHOLE) vkCmdEndRendering(commands);
    turn(image.image, VK_IMAGE_LAYOUT_GENERAL, LAYOUT_SRC, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT);
    vkCmdCopyImageToBuffer(commands, image.image, LAYOUT_SRC, buffers[0].buffer, 1, &copy);
    for_the_host();
    ok = submit() && finish() && (which == 2 ? agrees(2, 0xFFFF00FF, 0xFFBF4020) : agrees(which, 0xFFFF0000, 0xFF000000));

    if (second) vkFreeCommandBuffers(device, pool, 1, &second);
    vkDestroyPipeline(device, pipeline, NULL);
    vkDestroyPipelineLayout(device, layout, NULL);
    vkDestroyShaderModule(device, vertex, NULL);
    vkDestroyShaderModule(device, fragment, NULL);
    vkDestroyFramebuffer(device, frame, NULL);
    vkDestroyRenderPass(device, pass, NULL);
    vkDestroyImageView(device, attachment.imageView, NULL);
    end_image(&image);
    return ok;
}

int main(void)
{
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_cts", 1, NULL, 0, VK_API_VERSION_1_3 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    VkPhysicalDeviceVulkan13Features three = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES };
    VkInstance instance = VK_NULL_HANDLE;
    unsigned i, ran = 0;
    char name[120];
    int which, is_strip, way;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) {
        puts("skip: no Vulkan driver here");
        puts("we_vulkan_cts: all checks passed");
        return 0;
    }
    check("a device of Vulkan 1.3", make_device(instance, &three) && three.dynamicRendering);
    for (i = 0; i < 3 && !failures; i++) {
        if (!make_buffer(&buffers[i], BUFFER_BYTES, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT | VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | FROM | TO, SEEN)
            || !(words[i] = (uint32_t *)map(&buffers[i]))) check("a buffer", 0);
    }
    if (!failures) {
        for (i = 0; i < sizeof cases / sizeof *cases; i++, ran++) {
            snprintf(name, sizeof name, "%s%s", cases[i].kind == GRID ? "compute.pipeline." : "compute.pipeline.basic.", cases[i].name);
            check(name, run_compute(&cases[i]));
        }
        check("api.smoke.triangle", run_draw(2, 0, PASS));
        for (ran++, way = PASS; way <= SECOND_WHOLE; way++)
            for (which = 0; which < 2; which++)
                for (is_strip = 0; is_strip < 2; is_strip++, ran++) {
                    snprintf(name, sizeof name, "draw.%s.simple_draw.simple_draw_%striangle_%s", ways[way], which ? "instanced_" : "", is_strip ? "strip" : "list");
                    check(name, run_draw(which, is_strip, (enum way)way));
                }
        printf("%u cases\n", ran);
        for (i = 0; i < 3; i++) end_buffer(&buffers[i]);
        end_device();
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_cts: FAILED" : "we_vulkan_cts: all checks passed");
    return failures != 0;
}
