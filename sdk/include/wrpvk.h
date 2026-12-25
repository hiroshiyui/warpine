/* SPDX-License-Identifier: GPL-3.0-or-later */
/* wrpvk.h - Vulkan in PM windows for WE programs (ADR-0217).
 *
 * VK_WRP_pm_surface is Warpine's own instance extension, unknown to
 * Khronos: with VK_KHR_surface it makes a surface of a window, which
 * VK_KHR_swapchain then presents into. Build with $(OS2_WE_VULKAN)
 * (sdk/os2.mk), after ./vendor/setup_vulkan_headers.sh. */
#ifndef WRPVK_H
#define WRPVK_H

#include <os2.h>
#include <vulkan/vulkan.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VK_WRP_pm_surface 1
#define VK_WRP_PM_SURFACE_SPEC_VERSION 1
#define VK_WRP_PM_SURFACE_EXTENSION_NAME "VK_WRP_pm_surface"
#define VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP ((VkStructureType)1000999000)

typedef VkFlags VkPMSurfaceCreateFlagsWRP;

typedef struct VkPMSurfaceCreateInfoWRP {
    VkStructureType sType;           /* VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP */
    const void *pNext;               /* NULL */
    VkPMSurfaceCreateFlagsWRP flags; /* 0 */
    HWND hwnd;                       /* a window of this process's, commonly a client */
} VkPMSurfaceCreateInfoWRP;

typedef VkResult (VKAPI_PTR *PFN_vkCreatePMSurfaceWRP)(VkInstance instance, const VkPMSurfaceCreateInfoWRP *pCreateInfo,
                                                      const VkAllocationCallbacks *pAllocator, VkSurfaceKHR *pSurface);

/* VK_ERROR_INITIALIZATION_FAILED: hwnd is no window. */
VKAPI_ATTR VkResult VKAPI_CALL vkCreatePMSurfaceWRP(VkInstance instance, const VkPMSurfaceCreateInfoWRP *pCreateInfo,
                                                    const VkAllocationCallbacks *pAllocator, VkSurfaceKHR *pSurface);

#ifdef __cplusplus
}
#endif

#endif /* WRPVK_H */
