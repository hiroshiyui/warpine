# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_teapot/Makefile - the Utah teapot by OpenGL, OpenGL ES and
# Vulkan (ADR-0217). Build the tools first (cargo build --bin lx_link
# --bin os2rc) and fetch Khronos' headers (./vendor/setup_vulkan_headers.sh).
# After changing a shader or material.h: tools/shaders.sh we_teapot.

include ../../sdk/os2.mk

BUILD ?= .
OBJECTS = $(addprefix $(BUILD)/, we_teapot.o scene.o draw_gl.o draw_gles.o draw_vulkan.o)
HEADERS = $(wildcard *.h $(WARPINE_SDK)/include/*.h $(addprefix $(WARPINE_SDK)/include/, os2/*.h GL/*.h GLES2/*.h EGL/*.h))

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "we_teapot: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else ifeq ($(wildcard $(OS2_VULKAN_HEADER)),)
all:
	@echo "we_teapot: skipped, no Vulkan headers (./vendor/setup_vulkan_headers.sh)"
else
all: $(BUILD)/we_teapot.exe
endif

$(OBJECTS): $(BUILD)/%.o: %.c $(HEADERS)
	$(CC) $(OS2_WE_CFLAGS) $(OS2_WE_VULKAN) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_teapot.res: we_teapot.rc we_teapot.h
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/we_teapot.exe: $(OBJECTS) $(BUILD)/we_teapot.res $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(OBJECTS) $(BUILD)/we_teapot.res $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.res *.exe *.dbg

.PHONY: all clean
