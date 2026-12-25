# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_gles_test/Makefile - OpenGL ES through EGL, a WE program
# (ADR-0217). Build lx-link first (cargo build --bin lx_link).

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_gles_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_gles_test.exe
endif

$(BUILD)/we_gles_test.o: we_gles_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h $(WARPINE_SDK)/include/EGL/*.h $(WARPINE_SDK)/include/GLES2/*.h $(WARPINE_SDK)/include/GLES3/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_gles_test.exe: $(BUILD)/we_gles_test.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
