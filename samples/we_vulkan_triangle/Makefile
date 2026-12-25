# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_vulkan_triangle/Makefile - a triangle that turns in a PM window, by Vulkan (ADR-0217).
# Build lx-link first (cargo build --bin lx_link) and fetch Khronos' headers
# (./vendor/setup_vulkan_headers.sh).

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_vulkan_triangle: skipped, lx-link not built (cargo build --bin lx_link)"
else ifeq ($(wildcard $(OS2_VULKAN_HEADER)),)
all:
	@echo "we_vulkan_triangle: skipped, no Vulkan headers (./vendor/setup_vulkan_headers.sh)"
else
all: $(BUILD)/we_vulkan_triangle.exe
endif

$(BUILD)/we_vulkan_triangle.o: we_vulkan_triangle.c shaders.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) $(OS2_WE_VULKAN) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_vulkan_triangle.exe: $(BUILD)/we_vulkan_triangle.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
