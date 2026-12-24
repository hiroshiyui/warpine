# SPDX-License-Identifier: GPL-3.0-or-later
# samples/im_test/Makefile - the input method calls of programs (ADR-0215
# stage 4), <os2im.h>: one source built at both widths by
# GCC or clang with the SDK. `make` (CC=gcc) or `make CC=clang`; BUILD is
# where everything goes. Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "im_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/im_test.exe $(BUILD)/im_test_we.exe
endif

HEADERS = $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)

$(BUILD)/im_test.o: im_test.c $(HEADERS)
	$(CC) $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/im_test.exe: $(BUILD)/im_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

$(BUILD)/im_test_we.o: im_test.c $(HEADERS)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/im_test_we.exe: $(BUILD)/im_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
