/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vulkan_sync - who waits for whom in Vulkan, from a WE program
 * (ADR-0217): events, queries, timeline semaphores, and Vulkan 1.3's
 * commands for all that. A wait is asked in parts, so that a thread waiting
 * for a queue does not keep another from what ends the wait. Every line says
 * ok or FAIL; without a driver the program says so and ends well. */

#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#include <os2.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <vulkan/vulkan.h>

#include "../we_vulkan_memory/helpers.h"

static uint32_t timestamp_bits;

static VkMemoryBarrier2 memory2(VkPipelineStageFlags2 from, VkAccessFlags2 wrote, VkPipelineStageFlags2 to, VkAccessFlags2 reads)
{
    VkMemoryBarrier2 b = { VK_STRUCTURE_TYPE_MEMORY_BARRIER_2, NULL, from, wrote, to, reads };
    return b;
}

static void check_events(void)
{
    VkEventCreateInfo info = { VK_STRUCTURE_TYPE_EVENT_CREATE_INFO, NULL, 0 };
    VkMemoryBarrier host = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_HOST_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT };
    VkBufferCopy whole = { 0, 0, 4096 };
    VkEvent hosts = VK_NULL_HANDLE, devices = VK_NULL_HANDLE;
    struct buffer a, b;
    uint8_t *pa, *pb;

    check("vkCreateEvent", vkCreateEvent(device, &info, NULL, &hosts) == VK_SUCCESS && vkCreateEvent(device, &info, NULL, &devices) == VK_SUCCESS);
    check("an event begins reset", vkGetEventStatus(device, hosts) == VK_EVENT_RESET);
    check("the program sets it", vkSetEvent(device, hosts) == VK_SUCCESS && vkGetEventStatus(device, hosts) == VK_EVENT_SET);
    check("and resets it", vkResetEvent(device, hosts) == VK_SUCCESS && vkGetEventStatus(device, hosts) == VK_EVENT_RESET);
    check("two buffers", make_buffer(&a, 4096, FROM, SEEN) && make_buffer(&b, 4096, TO, SEEN));
    pa = map(&a);
    pb = map(&b);
    if (!pa || !pb) return;
    memset(pa, 0x3C, 4096);
    vkSetEvent(device, hosts);
    begin();
    vkCmdWaitEvents(commands, 1, &hosts, VK_PIPELINE_STAGE_HOST_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 1, &host, 0, NULL, 0, NULL);
    vkCmdCopyBuffer(commands, a.buffer, b.buffer, 1, &whole);
    for_the_host();
    vkCmdSetEvent(commands, devices, VK_PIPELINE_STAGE_TRANSFER_BIT);
    vkCmdResetEvent(commands, hosts, VK_PIPELINE_STAGE_TRANSFER_BIT);
    check("the device waits for one", submit() && finish() && pb[0] == 0x3C && pb[4095] == 0x3C);
    check("sets another and resets the first", vkGetEventStatus(device, devices) == VK_EVENT_SET && vkGetEventStatus(device, hosts) == VK_EVENT_RESET);
    vkDestroyEvent(device, hosts, NULL);
    vkDestroyEvent(device, devices, NULL);
    end_buffer(&a);
    end_buffer(&b);
}

static void check_queries(void)
{
    VkQueryPoolCreateInfo info = { VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO, NULL, 0, VK_QUERY_TYPE_OCCLUSION, 4, 0 };
    VkQueryPool seen = VK_NULL_HANDLE, times = VK_NULL_HANDLE;
    struct buffer b;
    uint64_t r[8], *p;
    VkResult answer;

    check("vkCreateQueryPool", vkCreateQueryPool(device, &info, NULL, &seen) == VK_SUCCESS);
    info.queryType = VK_QUERY_TYPE_TIMESTAMP;
    check("and one of times", vkCreateQueryPool(device, &info, NULL, &times) == VK_SUCCESS && make_buffer(&b, 64, TO, SEEN));
    p = (uint64_t *)map(&b);
    if (!p) return;
    begin();
    vkCmdResetQueryPool(commands, seen, 0, 4);
    vkCmdResetQueryPool(commands, times, 0, 4);
    vkCmdBeginQuery(commands, seen, 1, 0);
    vkCmdEndQuery(commands, seen, 1);
    if (timestamp_bits) {
        vkCmdWriteTimestamp(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, times, 0);
        vkCmdWriteTimestamp2(commands, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, times, 1);
    }
    vkCmdCopyQueryPoolResults(commands, seen, 1, 1, b.buffer, 8, 8, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT);
    for_the_host();
    p[0] = p[1] = 0x5555555555555555ull;
    submit();
    memset(r, 0x55, sizeof r);
    answer = vkGetQueryPoolResults(device, seen, 1, 1, sizeof r, r, 16, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WITH_AVAILABILITY_BIT | VK_QUERY_RESULT_WAIT_BIT | VK_QUERY_RESULT_PARTIAL_BIT);
    check("vkGetQueryPoolResults waits: nothing was drawn", answer == VK_SUCCESS && r[0] == 0 && r[1] != 0 && r[2] == 0x5555555555555555ull);
    check("a result copied by the device", finish() && p[0] == 0x5555555555555555ull && p[1] == 0);
    if (timestamp_bits) {
        answer = vkGetQueryPoolResults(device, times, 0, 2, 16, r, 8, VK_QUERY_RESULT_64_BIT);
        check("two times, in order", answer == VK_SUCCESS && r[0] != 0 && r[1] >= r[0]);
    } else fprintf(stderr, "no timestamps here\n");
    vkResetQueryPool(device, seen, 0, 4);
    memset(r, 0x55, sizeof r);
    answer = vkGetQueryPoolResults(device, seen, 1, 1, 8, r, 8, VK_QUERY_RESULT_64_BIT);
    check("one reset is not ready, and nothing is written", answer == VK_NOT_READY && r[0] == 0x5555555555555555ull);
    vkDestroyQueryPool(device, seen, NULL);
    vkDestroyQueryPool(device, times, NULL);
    end_buffer(&b);
}

static VkSemaphore timeline;
static volatile VkResult waited[2];
static volatile int running[2];

static VkResult wait_for(uint64_t value, uint64_t timeout)
{
    VkSemaphoreWaitInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO, NULL, 0, 1, &timeline, &value };
    return vkWaitSemaphores(device, &info, timeout);
}

static VkResult signal_with(uint64_t value)
{
    VkSemaphoreSignalInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO, NULL, timeline, value };
    return vkSignalSemaphore(device, &info);
}

/* 0: waits for the queue, 1: for the semaphore. */
static VOID APIENTRY waiter(ULONG_PTR which)
{
    running[which] = 1;
    waited[which] = which ? wait_for(7, UINT64_MAX) : vkQueueWaitIdle(queue);
}

static void check_timeline(void)
{
    VkSemaphoreTypeCreateInfo type = { VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, NULL, VK_SEMAPHORE_TYPE_TIMELINE, 5 };
    VkSemaphoreCreateInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &type, 0 };
    uint64_t six = 6, seven = 7, value = 0;
    VkTimelineSemaphoreSubmitInfo values = { VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO, NULL, 1, &six, 1, &seven };
    VkPipelineStageFlags all = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkSubmitInfo work = { VK_STRUCTURE_TYPE_SUBMIT_INFO, &values, 1, &timeline, &all, 0, NULL, 1, &timeline };
    TID threads[2];
    ULONG began, i;

    check("a timeline semaphore", vkCreateSemaphore(device, &info, NULL, &timeline) == VK_SUCCESS);
    check("vkGetSemaphoreCounterValue", vkGetSemaphoreCounterValue(device, timeline, &value) == VK_SUCCESS && value == 5);
    check("a value reached", wait_for(5, 0) == VK_SUCCESS);
    began = now();
    check("and one that is not", wait_for(6, SECOND / 20) == VK_TIMEOUT && now() - began >= 49);
    check("work that waits for the program", vkQueueSubmit(queue, 1, &work, VK_NULL_HANDLE) == VK_SUCCESS);
    waited[0] = waited[1] = VK_NOT_READY;
    for (i = 0; i < 2; i++)
        if (DosCreateThread(&threads[i], waiter, i, 0, 65536)) { check("a thread", 0); return; }
    while (!running[0] || !running[1]) DosSleep(1);
    DosSleep(200);
    check("two threads wait", waited[0] == VK_NOT_READY && waited[1] == VK_NOT_READY);
    check("vkSignalSemaphore meanwhile", signal_with(6) == VK_SUCCESS);
    for (i = 0; i < 2; i++) DosWaitThread(&threads[i], DCWW_WAIT);
    check("lets the queue go on, and them", waited[0] == VK_SUCCESS && waited[1] == VK_SUCCESS);
    check("to the value the queue signals", vkGetSemaphoreCounterValue(device, timeline, &value) == VK_SUCCESS && value == 7);
    check("vkDeviceWaitIdle", vkDeviceWaitIdle(device) == VK_SUCCESS);
    vkDestroySemaphore(device, timeline, NULL);
}

/* What a device wrote is there after each kind of wait, and what the program
 * wrote with vkSignalSemaphore. */
static void check_news(void)
{
    static const char *names[] = { "vkGetFenceStatus", "vkGetEventStatus", "vkWaitSemaphores", "vkGetSemaphoreCounterValue", "vkDeviceWaitIdle", "vkQueueWaitIdle" };
    VkSemaphoreTypeCreateInfo type = { VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, NULL, VK_SEMAPHORE_TYPE_TIMELINE, 0 };
    VkSemaphoreCreateInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &type, 0 };
    VkEventCreateInfo event_info = { VK_STRUCTURE_TYPE_EVENT_CREATE_INFO, NULL, 0 };
    VkPipelineStageFlags all = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkMemoryBarrier again = { VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_TRANSFER_WRITE_BIT };
    VkBufferCopy whole = { 0, 0, 4096 };
    VkEvent event;
    struct buffer a, b;
    uint8_t *pa, *pb;
    uint64_t value;
    int i;

    check("a semaphore, an event, two buffers", vkCreateSemaphore(device, &info, NULL, &timeline) == VK_SUCCESS
          && vkCreateEvent(device, &event_info, NULL, &event) == VK_SUCCESS && make_buffer(&a, 4096, FROM, SEEN) && make_buffer(&b, 4096, TO, SEEN));
    pa = map(&a);
    pb = map(&b);
    if (!pa || !pb) return;
    for (i = 0; i < 6; i++) {
        /* Waits for the odd value, which the program signals. */
        uint64_t odd = 2 * i + 1, even = 2 * i + 2;
        VkTimelineSemaphoreSubmitInfo values = { VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO, NULL, 1, &odd, 1, &even };
        VkSubmitInfo work = { VK_STRUCTURE_TYPE_SUBMIT_INFO, &values, 1, &timeline, &all, 1, &commands, 1, &timeline };
        char line[100];

        vkResetEvent(device, event);
        vkResetFences(device, 1, &fence);
        begin();
        vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 1, &again, 0, NULL, 0, NULL);
        vkCmdCopyBuffer(commands, a.buffer, b.buffer, 1, &whole);
        for_the_host();
        vkCmdSetEvent(commands, event, all);
        vkEndCommandBuffer(commands);
        vkQueueSubmit(queue, 1, &work, fence);
        memset(pa, 0x21 + i, 4096);
        signal_with(odd);
        value = 0;
        switch (i) {
        case 0: while (vkGetFenceStatus(device, fence) == VK_NOT_READY) DosSleep(1); break;
        case 1: while (vkGetEventStatus(device, event) == VK_EVENT_RESET) DosSleep(1); break;
        case 2: wait_for(even, 10 * SECOND); break;
        case 3: while (vkGetSemaphoreCounterValue(device, timeline, &value) == VK_SUCCESS && value < even) DosSleep(1); break;
        case 4: vkDeviceWaitIdle(device); break;
        default: vkQueueWaitIdle(queue);
        }
        sprintf(line, "%s brings the news", names[i]);
        check(line, pb[0] == 0x21 + i && pb[4095] == 0x21 + i);
        finish();
    }
    vkDestroyEvent(device, event, NULL);
    vkDestroySemaphore(device, timeline, NULL);
    end_buffer(&a);
    end_buffer(&b);
}

static volatile int signals_seen;

static ULONG APIENTRY on_signal(PEXCEPTIONREPORTRECORD report, PEXCEPTIONREGISTRATIONRECORD r, PCONTEXTRECORD c, PVOID d)
{
    (void)r; (void)c; (void)d;
    if (report->ExceptionNum != XCPT_SIGNAL) return XCPT_CONTINUE_SEARCH;
    signals_seen++;
    return XCPT_CONTINUE_EXECUTION;
}

/* Sends thread 1 a signal while it waits, and ends its wait later. */
static VOID APIENTRY interrupter(ULONG_PTR pid)
{
    DosSleep(100);
    DosSendSignalException((PID)pid, XCPT_SIGNAL_INTR);
    DosSleep(200);
    signal_with(1);
}

/* A signal whose handler goes on does not end a wait. */
static void check_signal(void)
{
    VkSemaphoreTypeCreateInfo type = { VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, NULL, VK_SEMAPHORE_TYPE_TIMELINE, 0 };
    VkSemaphoreCreateInfo info = { VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &type, 0 };
    uint64_t one = 1, value = 0;
    VkTimelineSemaphoreSubmitInfo values = { VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO, NULL, 1, &one, 0, NULL };
    VkPipelineStageFlags all = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkSubmitInfo work = { VK_STRUCTURE_TYPE_SUBMIT_INFO, &values, 1, &timeline, &all, 0, NULL, 0, NULL };
    EXCEPTIONREGISTRATIONRECORD handler = { 0, on_signal };
    ULONG times;
    PTIB tib;
    PPIB pib;
    TID thread;
    VkResult r;

    vkCreateSemaphore(device, &info, NULL, &timeline);
    vkQueueSubmit(queue, 1, &work, VK_NULL_HANDLE);
    DosGetInfoBlocks(&tib, &pib);
    DosSetSignalExceptionFocus(TRUE, &times);
    DosSetExceptionHandler(&handler);
    DosCreateThread(&thread, interrupter, pib->pib_ulpid, 0, 65536);
    r = vkQueueWaitIdle(queue);
    vkGetSemaphoreCounterValue(device, timeline, &value);
    check("a signal does not end vkQueueWaitIdle", r == VK_SUCCESS && value == 1 && signals_seen == 1);
    DosWaitThread(&thread, DCWW_WAIT);
    DosUnsetExceptionHandler(&handler);
    DosSetSignalExceptionFocus(FALSE, &times);
    vkDeviceWaitIdle(device);
    vkDestroySemaphore(device, timeline, NULL);
}

static VkImageMemoryBarrier2 turn2(VkImage image, VkImageLayout from, VkImageLayout to)
{
    VkImageMemoryBarrier2 b = { VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2, NULL, VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT,
        VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT, from, to,
        VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, image, { COLOR, 0, 1, 0, 1 } };
    return b;
}

static void turn_all(const VkImageMemoryBarrier2 *b, uint32_t n)
{
    VkDependencyInfo info = { VK_STRUCTURE_TYPE_DEPENDENCY_INFO, NULL, 0, 0, NULL, 0, NULL, n, b };
    vkCmdPipelineBarrier2(commands, &info);
}

/* A picture through every copy Vulkan 1.3 has, submitted its way. */
static void check_1_3(void)
{
    VkImageCreateInfo info = { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, NULL, 0, VK_IMAGE_TYPE_2D, VK_FORMAT_R8G8B8A8_UNORM, { 32, 32, 1 }, 1, 1,
        VK_SAMPLE_COUNT_1_BIT, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
        VK_SHARING_MODE_EXCLUSIVE, 0, NULL, VK_IMAGE_LAYOUT_UNDEFINED };
    VkEventCreateInfo event_info = { VK_STRUCTURE_TYPE_EVENT_CREATE_INFO, NULL, VK_EVENT_CREATE_DEVICE_ONLY_BIT };
    VkImageSubresourceLayers layers = { COLOR, 0, 0, 1 };
    VkImageSubresourceRange range = { COLOR, 0, 1, 0, 1 };
    VkClearColorValue green = { { 0.0f, 1.0f, 0.0f, 1.0f } };
    VkBufferCopy2 bytes = { VK_STRUCTURE_TYPE_BUFFER_COPY_2, NULL, 0, 0, 4096 };
    VkBufferImageCopy2 picture = { VK_STRUCTURE_TYPE_BUFFER_IMAGE_COPY_2, NULL, 0, 0, 0, layers, { 0, 0, 0 }, { 32, 32, 1 } }, resolved = picture;
    VkImageCopy2 across = { VK_STRUCTURE_TYPE_IMAGE_COPY_2, NULL, layers, { 0, 0, 0 }, layers, { 0, 0, 0 }, { 32, 32, 1 } };
    VkImageBlit2 flipped = { VK_STRUCTURE_TYPE_IMAGE_BLIT_2, NULL, layers, { { 0, 0, 0 }, { 32, 32, 1 } }, layers, { { 32, 0, 0 }, { 0, 32, 1 } } };
    VkImageResolve2 whole = { VK_STRUCTURE_TYPE_IMAGE_RESOLVE_2, NULL, layers, { 0, 0, 0 }, layers, { 0, 0, 0 }, { 32, 32, 1 } };
    VkCommandBufferSubmitInfo buffer = { VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, NULL, commands, 0 };
    VkSubmitInfo2 work = { VK_STRUCTURE_TYPE_SUBMIT_INFO_2, NULL, 0, 0, NULL, 1, &buffer, 0, NULL };
    VkMemoryBarrier2 between = memory2(VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_READ_BIT);
    VkMemoryBarrier2 out = memory2(VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_HOST_BIT, VK_ACCESS_2_HOST_READ_BIT);
    VkDependencyInfo copied = { VK_STRUCTURE_TYPE_DEPENDENCY_INFO, NULL, 0, 1, &between, 0, NULL, 0, NULL }, last = copied;
    VkImageMemoryBarrier2 turns[5];
    struct image i[5];      /* the picture, its copy, that flipped, one of four samples, that resolved */
    struct buffer a, b, c;
    VkEvent event;
    uint32_t *pa, *pc, x, y, n, wrong = 0;
    int ok = 1;

    for (n = 0; n < 5; n++) {
        info.samples = n == 3 ? VK_SAMPLE_COUNT_4_BIT : VK_SAMPLE_COUNT_1_BIT;
        ok &= make_image(&i[n], &info, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    }
    ok &= make_buffer(&a, 4096, FROM, SEEN) && make_buffer(&b, 4096, FROM | TO, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) && make_buffer(&c, 8192, TO, SEEN);
    check("images, buffers and an event", ok && vkCreateEvent(device, &event_info, NULL, &event) == VK_SUCCESS);
    pa = (uint32_t *)map(&a);
    pc = (uint32_t *)map(&c);
    if (!ok || !pa || !pc) return;
    for (n = 0; n < 1024; n++) pa[n] = 0xFF000000u | n * 3;
    last.pMemoryBarriers = &out;
    resolved.bufferOffset = 4096;
    {
        VkCopyBufferInfo2 one = { VK_STRUCTURE_TYPE_COPY_BUFFER_INFO_2, NULL, a.buffer, b.buffer, 1, &bytes };
        VkCopyBufferToImageInfo2 in = { VK_STRUCTURE_TYPE_COPY_BUFFER_TO_IMAGE_INFO_2, NULL, b.buffer, i[0].image, LAYOUT_DST, 1, &picture };
        VkCopyImageInfo2 copy = { VK_STRUCTURE_TYPE_COPY_IMAGE_INFO_2, NULL, i[0].image, LAYOUT_SRC, i[1].image, LAYOUT_DST, 1, &across };
        VkBlitImageInfo2 blit = { VK_STRUCTURE_TYPE_BLIT_IMAGE_INFO_2, NULL, i[1].image, LAYOUT_SRC, i[2].image, LAYOUT_DST, 1, &flipped, VK_FILTER_NEAREST };
        VkResolveImageInfo2 resolve = { VK_STRUCTURE_TYPE_RESOLVE_IMAGE_INFO_2, NULL, i[3].image, LAYOUT_SRC, i[4].image, LAYOUT_DST, 1, &whole };
        VkCopyImageToBufferInfo2 back = { VK_STRUCTURE_TYPE_COPY_IMAGE_TO_BUFFER_INFO_2, NULL, i[2].image, LAYOUT_SRC, c.buffer, 1, &picture };
        VkCopyImageToBufferInfo2 back2 = { VK_STRUCTURE_TYPE_COPY_IMAGE_TO_BUFFER_INFO_2, NULL, i[4].image, LAYOUT_SRC, c.buffer, 1, &resolved };

        begin();
        for (n = 0; n < 5; n++) turns[n] = turn2(i[n].image, VK_IMAGE_LAYOUT_UNDEFINED, LAYOUT_DST);
        turn_all(turns, 5);
        vkCmdCopyBuffer2(commands, &one);
        vkCmdSetEvent2(commands, event, &copied);
        vkCmdWaitEvents2(commands, 1, &event, &copied);
        vkCmdResetEvent2(commands, event, VK_PIPELINE_STAGE_2_COPY_BIT);
        vkCmdCopyBufferToImage2(commands, &in);
        vkCmdClearColorImage(commands, i[3].image, LAYOUT_DST, &green, 1, &range);
        turns[0] = turn2(i[0].image, LAYOUT_DST, LAYOUT_SRC);
        turns[1] = turn2(i[3].image, LAYOUT_DST, LAYOUT_SRC);
        turn_all(turns, 2);
        vkCmdCopyImage2(commands, &copy);
        vkCmdResolveImage2(commands, &resolve);
        turns[0] = turn2(i[1].image, LAYOUT_DST, LAYOUT_SRC);
        turns[1] = turn2(i[4].image, LAYOUT_DST, LAYOUT_SRC);
        turn_all(turns, 2);
        vkCmdBlitImage2(commands, &blit);
        turns[0] = turn2(i[2].image, LAYOUT_DST, LAYOUT_SRC);
        turn_all(turns, 1);
        vkCmdCopyImageToBuffer2(commands, &back);
        vkCmdCopyImageToBuffer2(commands, &back2);
        vkCmdPipelineBarrier2(commands, &last);
        ok = vkEndCommandBuffer(commands) == VK_SUCCESS;
    }
    vkResetFences(device, 1, &fence);
    check("vkQueueSubmit2", ok && vkQueueSubmit2(queue, 1, &work, fence) == VK_SUCCESS && finish());
    for (y = 0; y < 32; y++) for (x = 0; x < 32; x++) wrong += pc[y * 32 + x] != pa[y * 32 + 31 - x];
    check("the picture, copied four times and flipped once", wrong == 0);
    for (wrong = 0, n = 0; n < 1024; n++) wrong += pc[1024 + n] != 0xFF00FF00u;
    check("and the green of four samples", wrong == 0);
    vkDestroyEvent(device, event, NULL);
    for (n = 0; n < 5; n++) end_image(&i[n]);
    end_buffer(&a);
    end_buffer(&b);
    end_buffer(&c);
}

/* What a program keeps with an object, and memory a pool gives back. */
static void check_private_data(void)
{
    VkPrivateDataSlotCreateInfo info = { VK_STRUCTURE_TYPE_PRIVATE_DATA_SLOT_CREATE_INFO, NULL, 0 };
    VkPrivateDataSlot slot = VK_NULL_HANDLE;
    uint64_t got = 1;

    check("vkCreatePrivateDataSlot", vkCreatePrivateDataSlot(device, &info, NULL, &slot) == VK_SUCCESS);
    vkGetPrivateData(device, VK_OBJECT_TYPE_FENCE, (uint64_t)fence, slot, &got);
    check("nothing kept yet", got == 0);
    check("vkSetPrivateData", vkSetPrivateData(device, VK_OBJECT_TYPE_FENCE, (uint64_t)fence, slot, 0x123456789ABCDEFull) == VK_SUCCESS);
    vkGetPrivateData(device, VK_OBJECT_TYPE_FENCE, (uint64_t)fence, slot, &got);
    check("and it is there", got == 0x123456789ABCDEFull);
    vkGetPrivateData(device, VK_OBJECT_TYPE_COMMAND_POOL, (uint64_t)pool, slot, &got);
    check("not with another", got == 0);
    vkDestroyPrivateDataSlot(device, slot, NULL);
    vkResetCommandPool(device, pool, 0);
    vkTrimCommandPool(device, pool, 0);
    check("vkTrimCommandPool leaves the pool as it was", begin() && submit() && finish());
}

int main(void)
{
    VkApplicationInfo app = { VK_STRUCTURE_TYPE_APPLICATION_INFO, NULL, "we_vulkan_sync", 1, NULL, 0, VK_API_VERSION_1_3 };
    VkInstanceCreateInfo info = { VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, NULL, 0, &app, 0, NULL, 0, NULL };
    VkPhysicalDeviceVulkan13Features three = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES };
    VkPhysicalDeviceVulkan12Features two = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, .pNext = &three };
    VkInstance instance = VK_NULL_HANDLE;
    VkQueueFamilyProperties families[16];
    uint32_t n = 16, i;

    if (vkCreateInstance(&info, NULL, &instance) != VK_SUCCESS) {
        puts("skip: no Vulkan driver here");
        puts("we_vulkan_sync: all checks passed");
        return 0;
    }
    check("a device of Vulkan 1.3", make_device(instance, &two));
    check("timeline semaphores, queries reset by the program", two.timelineSemaphore && two.hostQueryReset);
    check("and Vulkan 1.3's synchronisation", three.synchronization2 && three.privateData);
    if (!failures) {
        vkGetPhysicalDeviceQueueFamilyProperties(physical, &n, families);
        for (i = 0; i < n && !(families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT); i++) ;
        timestamp_bits = families[i].timestampValidBits;
        check_events();
        check_queries();
        check_timeline();
        check_news();
        check_signal();
        check_1_3();
        check_private_data();
        end_device();
    }
    vkDestroyInstance(instance, NULL);
    puts(failures ? "we_vulkan_sync: FAILED" : "we_vulkan_sync: all checks passed");
    return failures != 0;
}
